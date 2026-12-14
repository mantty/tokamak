package com.tokamak.plugins.files

import android.Manifest
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.provider.MediaStore
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import androidx.core.content.FileProvider
import com.tokamak.runtime.TokamakHost
import com.tokamak.runtime.TokamakPlugin
import com.tokamak.runtime.TokamakPluginBody
import com.tokamak.runtime.TokamakPluginError
import java.io.File
import java.io.FileOutputStream
import java.util.UUID
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext

/** A file the user chose or took, kept by the plugin until [TokamakFilesPlugin.read] returns it. */
data class ChosenFile(
    /** Names the file for [TokamakFilesPlugin.read]. */
    val id: String,
    val name: String,
    /** The file's MIME type, or `application/octet-stream` when unknown. */
    val type: String,
    /** The file's size in bytes. */
    val size: Long,
)

class TokamakFilesPlugin(private val host: TokamakHost) : TokamakPlugin {
    override val id = "files"

    private val io = Executors.newSingleThreadExecutor()
    private val root = File(host.context.cacheDir, "tokamak-files")
    private val chosen = File(root, "chosen")
    private val photos = File(root, "photos")
    private val opened = File(root, "opened")
    private val authority = "${host.context.packageName}.tokamak.files"

    init {
        // Files from an earlier run were chosen for a page that is gone.
        io.execute { listOf(chosen, photos, opened).forEach { it.deleteRecursively() } }
    }

    override fun executor(method: String): Executor = if (method == "read") io else super.executor(method)

    /**
     * Opens the system picker for files of the [accept] types (MIME types such as `image/png` or `image/` with a wildcard, or
     * extensions such as `.pdf`; any file when empty), one or, with [multiple], several. Returns
     * the files chosen, none when the user cancels.
     */
    suspend fun pick(accept: List<String>, multiple: Boolean): List<ChosenFile> {
        val types = accept.mapNotNull(::mimeType).distinct()
        val request = Intent(Intent.ACTION_GET_CONTENT)
            .addCategory(Intent.CATEGORY_OPENABLE)
            .setType(types.singleOrNull() ?: "*/*")
            .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, multiple)
        if (types.size > 1) request.putExtra(Intent.EXTRA_MIME_TYPES, types.toTypedArray())
        val result = openForResult(request) ?: throw TokamakPluginError.notSupported("No app can choose files")
        if (result.code != Activity.RESULT_OK) return emptyList()
        val data = result.data ?: return emptyList()
        val uris = data.clipData?.let { clip -> List(clip.itemCount) { clip.getItemAt(it).uri } }
            ?: listOfNotNull(data.data)
        return withContext(Dispatchers.IO) { uris.map(::keep) }
    }

    /**
     * Opens the camera app to take one photo. Returns it, or null when the user cancels. An app
     * that declares the `CAMERA` permission must hold it, so the user is asked for it first.
     */
    suspend fun takePhoto(): ChosenFile? {
        if (declares(Manifest.permission.CAMERA)) {
            val granted = host.requestPermissions(setOf(Manifest.permission.CAMERA))[Manifest.permission.CAMERA]
            if (granted != true) throw TokamakPluginError("NotAllowedError", "Camera permission was refused")
        }
        photos.mkdirs()
        val name = "photo-${System.currentTimeMillis()}.jpg"
        val file = File(photos, name)
        val uri = FileProvider.getUriForFile(host.context, authority, file)
        val request = Intent(MediaStore.ACTION_IMAGE_CAPTURE)
            .putExtra(MediaStore.EXTRA_OUTPUT, uri)
            .addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION or Intent.FLAG_GRANT_READ_URI_PERMISSION)
        request.clipData = ClipData.newRawUri(null, uri)
        val result = openForResult(request) ?: throw TokamakPluginError.notSupported("No camera app is available")
        return withContext(Dispatchers.IO) {
            if (result.code != Activity.RESULT_OK || file.length() == 0L) {
                file.delete()
                return@withContext null
            }
            val id = UUID.randomUUID().toString()
            chosen.mkdirs()
            if (!file.renameTo(File(chosen, id))) throw TokamakPluginError("UnknownError", "The photo could not be kept")
            ChosenFile(id, name, "image/jpeg", File(chosen, id).length())
        }
    }

    /** The contents of the chosen file [id], which the plugin then forgets. */
    fun read(id: String): ByteArray {
        val file = File(chosen, id)
        if (!ID.matches(id) || !file.isFile) throw TokamakPluginError("NotFoundError", "No chosen file has this id")
        return try {
            file.readBytes()
        } finally {
            file.delete()
        }
    }

    /**
     * Saves [file], named [name], and opens it in an app that handles [type], or offers it to share
     * when none does.
     */
    suspend fun open(name: String, type: String, file: TokamakPluginBody) {
        val mime = type.ifBlank { mimeType(".${name.substringAfterLast('.', "")}") ?: "application/octet-stream" }
        val saved = withContext(Dispatchers.IO) {
            val folder = File(opened, UUID.randomUUID().toString()).apply { mkdirs() }
            val target = File(folder, name.replace(Regex("[/\\\\]"), "_").ifBlank { "file" })
            FileOutputStream(target).use { output ->
                while (true) output.write(file.next() ?: break)
            }
            target
        }
        val activity = host.requireForegroundActivity()
        val uri = FileProvider.getUriForFile(host.context, authority, saved)
        val view = Intent(Intent.ACTION_VIEW)
            .setDataAndType(uri, mime)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        try {
            activity.startActivity(view)
        } catch (_: ActivityNotFoundException) {
            val share = Intent(Intent.ACTION_SEND)
                .setType(mime)
                .putExtra(Intent.EXTRA_STREAM, uri)
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            share.clipData = ClipData.newRawUri(null, uri)
            activity.startActivity(Intent.createChooser(share, null))
        }
    }

    /** Opens [request] in another app; what it returned, or null when no app handles it. */
    private suspend fun openForResult(request: Intent): Returned.Result? {
        val activity = host.requireForegroundActivity()
        val returned = suspendCancellableCoroutine { continuation ->
            val forget = TokamakFilesActivity.open(activity, request) { continuation.resume(it) }
            continuation.invokeOnCancellation { forget() }
        }
        return returned as? Returned.Result
    }

    /** Copies [uri]'s contents, which may be readable only for a while, into the plugin's cache. */
    private fun keep(uri: Uri): ChosenFile {
        val resolver = host.context.contentResolver
        var name: String? = null
        resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) name = cursor.getString(0)
        }
        val id = UUID.randomUUID().toString()
        chosen.mkdirs()
        val target = File(chosen, id)
        val input = resolver.openInputStream(uri) ?: throw TokamakPluginError("NotReadableError", "The chosen file could not be read")
        input.use { source -> FileOutputStream(target).use { source.copyTo(it) } }
        val fileName = name ?: uri.lastPathSegment ?: "file"
        val type = resolver.getType(uri) ?: mimeType(".${fileName.substringAfterLast('.', "")}") ?: "application/octet-stream"
        return ChosenFile(id, fileName, type, target.length())
    }

    private fun declares(permission: String): Boolean {
        val info = host.context.packageManager.getPackageInfo(host.context.packageName, PackageManager.GET_PERMISSIONS)
        return info.requestedPermissions?.contains(permission) == true
    }

    private companion object {
        val ID = Regex("^[0-9a-f-]{36}$")

        /** A MIME type for an `accept` entry: itself, or the type of an extension such as `.pdf`. */
        fun mimeType(accept: String): String? {
            val entry = accept.trim().lowercase()
            if (entry.contains('/')) return entry
            val extension = entry.removePrefix(".").takeIf { it.isNotEmpty() } ?: return null
            return MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension)
        }

        /** The next chunk of the body, or null after the last. */
        suspend fun TokamakPluginBody.next(): ByteArray? = suspendCancellableCoroutine { continuation ->
            read { chunk -> chunk.fold({ continuation.resume(it) }, { continuation.resumeWithException(it) }) }
        }
    }
}
