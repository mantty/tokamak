//! What a read and a write ask of a bucket, and the conditions on an
//! object's etag and upload time, as R2 evaluates them.

use serde::Deserialize;
use tokamak_macros::JsType;

use super::failure::Failure;
use super::metadata::ObjectMetadata;
use super::object::R2Object;
use super::range::{Bounds, Range, header_range};

/// What a read asks for: conditions, and a range as bounds or as a `Range`
/// header's value.
#[derive(Debug, Default, Deserialize, JsType)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GetRequest {
    pub(super) only_if: Option<Conditional>,
    pub(super) range: Option<Bounds>,
    pub(super) range_header: Option<String>,
}

/// How a write records an object: with conditions, and its metadata.
#[derive(Debug, Deserialize, JsType)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PutRequest {
    pub(super) only_if: Option<Conditional>,
    pub(super) metadata: ObjectMetadata,
}

impl GetRequest {
    /// The bytes the request selects of a `size`-byte object. A header that
    /// selects no single satisfiable range selects them all.
    pub(super) fn range(&self, size: u64) -> Result<Range, Failure> {
        match (&self.range_header, &self.range) {
            (Some(header), _) => Ok(header_range(header, size).unwrap_or(Range::whole(size))),
            (None, Some(bounds)) => bounds.resolve(size),
            (None, None) => Ok(Range::whole(size)),
        }
    }
}

/// Whether `object`, or the absence of one, meets the conditions of
/// `only_if`.
pub(super) fn meets(only_if: Option<&Conditional>, object: Option<&R2Object>) -> bool {
    let current = object.map(|object| (object.etag.as_str(), object.uploaded));
    only_if.is_none_or(|only_if| only_if.holds(current))
}

/// The conditions a read or write carries in `onlyIf`.
#[derive(Debug, Deserialize, JsType)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Conditional {
    etag_matches: Option<Vec<Etag>>,
    etag_does_not_match: Option<Vec<Etag>>,
    /// Milliseconds since the epoch.
    uploaded_before: Option<i64>,
    /// Milliseconds since the epoch.
    uploaded_after: Option<i64>,
    #[serde(default)]
    seconds_granularity: bool,
}

/// An etag a condition names.
#[derive(Debug, Deserialize, JsType)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(crate) enum Etag {
    Strong { value: String },
    Weak { value: String },
    Wildcard,
}

impl Conditional {
    /// Whether the object with `etag`, uploaded at `uploaded` milliseconds
    /// since the epoch, meets the conditions; `current` is none when no
    /// object has the key.
    ///
    /// `uploadedBefore` also holds when `etagMatches` does, and
    /// `uploadedAfter` when `etagDoesNotMatch` does.
    pub(crate) fn holds(&self, current: Option<(&str, i64)>) -> bool {
        let Some((etag, uploaded)) = current else {
            return self.etag_matches.is_none() && self.uploaded_after.is_none();
        };
        let time = |milliseconds: i64| {
            if self.seconds_granularity {
                milliseconds.div_euclid(1000) * 1000
            } else {
                milliseconds
            }
        };
        let uploaded = time(uploaded);
        let matches = self
            .etag_matches
            .as_ref()
            .is_none_or(|etags| includes(etags, etag, false));
        let does_not_match = self
            .etag_does_not_match
            .as_ref()
            .is_none_or(|etags| !includes(etags, etag, true));
        let modified_since = self
            .uploaded_after
            .is_none_or(|after| time(after) < uploaded)
            || (self.etag_does_not_match.is_some() && does_not_match);
        let unmodified_since = self
            .uploaded_before
            .is_none_or(|before| uploaded < time(before))
            || (self.etag_matches.is_some() && matches);
        matches && does_not_match && modified_since && unmodified_since
    }
}

/// Whether `etags` names `etag`; weak etags count only when `weak` is set.
fn includes(etags: &[Etag], etag: &str, weak: bool) -> bool {
    etags.iter().any(|candidate| match candidate {
        Etag::Wildcard => true,
        Etag::Strong { value } => value == etag,
        Etag::Weak { value } => weak && value == etag,
    })
}

#[cfg(test)]
mod tests {
    use super::Conditional;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn conditional(json: &str) -> serde_json::Result<Conditional> {
        serde_json::from_str(json)
    }

    const OBJECT: Option<(&str, i64)> = Some(("abc", 10_500));

    #[test]
    fn matches_etags_strongly_and_excludes_them_weakly() -> TestResult {
        let strong = r#"[{"type": "strong", "value": "abc"}]"#;
        let weak = r#"[{"type": "weak", "value": "abc"}]"#;
        let wildcard = r#"[{"type": "wildcard"}]"#;

        for (condition, etags, current, holds) in [
            ("etagMatches", strong, OBJECT, true),
            ("etagMatches", weak, OBJECT, false),
            ("etagMatches", wildcard, OBJECT, true),
            ("etagDoesNotMatch", weak, OBJECT, false),
            ("etagDoesNotMatch", wildcard, OBJECT, false),
            ("etagDoesNotMatch", wildcard, None, true),
            ("etagMatches", wildcard, None, false),
        ] {
            let json = format!(r#"{{"{condition}": {etags}}}"#);
            assert_eq!(
                conditional(&json)?.holds(current),
                holds,
                "{json} on {current:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn compares_upload_times_optionally_by_the_second() -> TestResult {
        for (json, current, holds) in [
            (r#"{"uploadedAfter": 10000}"#, OBJECT, true),
            (
                r#"{"uploadedAfter": 10000, "secondsGranularity": true}"#,
                OBJECT,
                false,
            ),
            (r#"{"uploadedBefore": 10500}"#, OBJECT, false),
            (r#"{"uploadedBefore": 10501}"#, OBJECT, true),
            (r#"{"uploadedAfter": 10000}"#, None, false),
            (r#"{"uploadedBefore": 0}"#, None, true),
        ] {
            assert_eq!(
                conditional(json)?.holds(current),
                holds,
                "{json} on {current:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn lets_a_held_etag_condition_override_its_time_condition() -> TestResult {
        assert!(
            conditional(
                r#"{"uploadedBefore": 0, "etagMatches": [{"type": "strong", "value": "abc"}]}"#
            )?
            .holds(OBJECT)
        );
        assert!(
            conditional(r#"{"uploadedAfter": 99999, "etagDoesNotMatch": [{"type": "strong", "value": "x"}]}"#)?
                .holds(OBJECT)
        );
        Ok(())
    }
}
