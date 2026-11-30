//! The connections a Worker makes and what travels over them: fetch, TCP and TLS
//! sockets, the HTTP client, URLs and `HTMLRewriter`.

pub(crate) mod connections;
pub(crate) mod html_rewriter;
pub(crate) mod http_client;
pub(crate) mod url;
