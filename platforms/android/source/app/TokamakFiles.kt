package com.tokamak.runtime

import android.Manifest
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Intent
import android.net.Uri
import android.provider.MediaStore
import android.util.Base64
import android.util.Log
import android.webkit.MimeTypeMap
import android.webkit.URLUtil
import android.webkit.ValueCallback
import android.webkit.WebChromeClient
import android.webkit.WebView
import androidx.core.content.FileProvider
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import org.json.JSONObject
import java.io.File

private const val TAG = "tokamak"
private const val CHOOSE_FILES = 0x7f01
private const val BRIDGE = "__tokamakFiles"

/**
 * Files between the page and the device: `<input type=file>` (the system picker, or the camera for
 * `capture`) and downloads. A download opens in an app that handles its type, else in the share
 * sheet.
 */
internal class TokamakFiles(private val activity: Activity, private val app: TokamakApplication) {
    private var pending: ValueCallback<Array<Uri>>? = null
    private var photo: Uri? = null

    private val authority = "${activity.packageName}.tokamak.files"

    fun choose(callback: ValueCallback<Array<Uri>>, params: WebChromeClient.FileChooserParams): Boolean {
        pending?.onReceiveValue(null)
        pending = callback
        val images = params.acceptTypes.any { it.startsWith("image/") }
        if (params.isCaptureEnabled && images) {
            // Without camera permission or a camera app, the picker opens instead.
            app.permissionRequests.request(setOf(Manifest.permission.CAMERA)) { granted ->
                if (granted[Manifest.permission.CAMERA] != true || !capture()) pick(params, images)
            }
            return true
        }
        return pick(params, images)
    }

    private fun pick(params: WebChromeClient.FileChooserParams, images: Boolean): Boolean {
        val picker = params.createIntent().apply {
            if (params.mode == WebChromeClient.FileChooserParams.MODE_OPEN_MULTIPLE) {
                putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
            }
        }
        // The chooser offers the camera beside files for images, once the camera is allowed.
        val cameraAllowed = app.permissionRequests.isGranted(Manifest.permission.CAMERA)
        val camera = if (images && cameraAllowed) cameraIntent() else null
        val intent = Intent.createChooser(picker, null).apply {
            camera?.let { putExtra(Intent.EXTRA_INITIAL_INTENTS, arrayOf(it)) }
        }
        return start(intent)
    }

    /** Opens the camera; false when there's no camera app to open. */
    private fun capture(): Boolean {
        val camera = cameraIntent() ?: return false
        return try {
            activity.startActivityForResult(camera, CHOOSE_FILES)
            true
        } catch (_: ActivityNotFoundException) {
            photo = null
            false
        }
    }

    private fun cameraIntent(): Intent? {
        val file = File(shared("photos"), "photo-${System.currentTimeMillis()}.jpg")
        val uri = runCatching { FileProvider.getUriForFile(activity, authority, file) }.getOrNull() ?: return null
        photo = uri
        return Intent(MediaStore.ACTION_IMAGE_CAPTURE).apply {
            putExtra(MediaStore.EXTRA_OUTPUT, uri)
            clipData = ClipData.newRawUri(null, uri)
            addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION or Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
    }

    private fun start(intent: Intent): Boolean =
        try {
            activity.startActivityForResult(intent, CHOOSE_FILES)
            true
        } catch (error: ActivityNotFoundException) {
            Log.w(TAG, "no app can choose files", error)
            finish(null)
            false
        }

    /** Returns true when the result was a file choice. */
    fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?): Boolean {
        if (requestCode != CHOOSE_FILES) return false
        if (resultCode != Activity.RESULT_OK) {
            finish(null)
            return true
        }
        val chosen = WebChromeClient.FileChooserParams.parseResult(resultCode, data)
            ?: data?.clipData?.let { clip -> Array(clip.itemCount) { clip.getItemAt(it).uri } }
        // The camera writes to the file it was given and returns no data.
        val taken = photo?.takeIf {
            chosen.isNullOrEmpty() && File(shared("photos"), it.lastPathSegment ?: "").length() > 0
        }
        finish(chosen?.takeIf { it.isNotEmpty() } ?: taken?.let { arrayOf(it) })
        return true
    }

    private fun finish(uris: Array<Uri>?) {
        pending?.onReceiveValue(uris)
        pending = null
        photo = null
    }

    /**
     * Lets the page hand over a `blob:` or `data:` download, which only the page can read. Only the
     * app's own origin, in the top frame, gets the bridge: other pages the WebView shows, and their
     * frames, can't write files or open them.
     */
    fun attach(webView: WebView) {
        if (WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) {
            WebViewCompat.addWebMessageListener(webView, BRIDGE, setOf("https://${app.appHost}")) { _, message, _, isMainFrame, _ ->
                val data = message.data
                if (isMainFrame && data != null) save(data)
            }
        } else {
            Log.w(TAG, "this WebView can't take blob: or data: downloads from the page")
        }
        webView.setDownloadListener { url, _, contentDisposition, mimeType, _ ->
            val name = URLUtil.guessFileName(url, contentDisposition, mimeType)
            if (url.startsWith("blob:") || url.startsWith("data:")) {
                webView.evaluateJavascript(readInPage(url, name, mimeType), null)
            } else {
                open(Uri.parse(url), mimeType)
            }
        }
    }

    private fun readInPage(url: String, name: String, mimeType: String): String {
        val quoted = { value: String -> "'" + value.replace("\\", "\\\\").replace("'", "\\'") + "'" }
        return """
            (async () => {
              if (!window.$BRIDGE) return console.error('[tokamak] downloads from this page are not allowed');
              try {
                const blob = await (await fetch(${quoted(url)})).blob();
                const data = await new Promise((resolve, reject) => {
                  const reader = new FileReader();
                  reader.onload = () => resolve(String(reader.result).split(',')[1] || '');
                  reader.onerror = () => reject(reader.error);
                  reader.readAsDataURL(blob);
                });
                window.$BRIDGE.postMessage(JSON.stringify({ data, name: ${quoted(name)}, type: blob.type || ${quoted(mimeType)} }));
              } catch (error) {
                console.error('[tokamak] download failed', error);
              }
            })();
        """.trimIndent()
    }

    /**
     * Saves a download the page sent as `{ data, name, type }`, `data` in base64, away from the UI
     * thread the message arrives on, then opens it.
     */
    private fun save(message: String) = Thread {
        val download = runCatching { JSONObject(message) }.getOrNull() ?: return@Thread
        val name = download.optString("name").ifBlank { "download" }.replace(Regex("[/\\\\]"), "_")
        val file = File(shared("downloads"), name)
        runCatching { file.writeBytes(Base64.decode(download.optString("data"), Base64.DEFAULT)) }
            .onFailure {
                Log.w(TAG, "could not save download", it)
                return@Thread
            }
        val type = download.optString("type").ifBlank {
            MimeTypeMap.getSingleton().getMimeTypeFromExtension(file.extension) ?: "application/octet-stream"
        }
        activity.runOnUiThread { open(FileProvider.getUriForFile(activity, authority, file), type) }
    }.start()

    /** Opens the file in an app that handles its type, else offers it to share. */
    private fun open(uri: Uri, mimeType: String) {
        val view = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, mimeType)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        val share = Intent(Intent.ACTION_SEND).apply {
            type = mimeType
            putExtra(Intent.EXTRA_STREAM, uri)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        // Package visibility hides other apps from resolveActivity, so opening is tried directly.
        try {
            activity.startActivity(view)
        } catch (_: ActivityNotFoundException) {
            runCatching { activity.startActivity(Intent.createChooser(share, null)) }
                .onFailure { Log.w(TAG, "no app can open or share $mimeType", it) }
        }
    }

    /** A folder under the app's cache that the FileProvider shares. */
    private fun shared(folder: String): File = File(activity.cacheDir, "tokamak/$folder").apply { mkdirs() }
}
