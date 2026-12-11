package com.tokamak.plugins.files

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.os.Bundle
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/** What another app returned: its result code and data, or the failure to open it. */
internal sealed interface Returned {
    data class Result(val code: Int, val data: Intent?) : Returned

    data object NoApp : Returned
}

/**
 * An invisible activity that opens another app's screen, such as the system picker or the camera,
 * and receives its result, so the plugin needs nothing from the app's own activity. It finishes as
 * soon as the result arrives.
 */
class TokamakFilesActivity : Activity() {
    private var key: String? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        key = intent.getStringExtra(KEY)
        // Recreated while the other app is open: its result still comes here.
        if (savedInstanceState != null) return
        // The typed overload needs Android 13; the plugin runs from Android 12.
        @Suppress("DEPRECATION")
        val request = intent.getParcelableExtra<Intent>(REQUEST)
        if (request == null) {
            deliver(Returned.Result(RESULT_CANCELED, null))
            return
        }
        try {
            @Suppress("DEPRECATION")
            startActivityForResult(request, REQUEST_CODE)
        } catch (_: ActivityNotFoundException) {
            deliver(Returned.NoApp)
        }
    }

    @Deprecated("The platform Activity has no Activity Result API")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode == REQUEST_CODE) deliver(Returned.Result(resultCode, data))
    }

    override fun onDestroy() {
        // Finished without a result, for example by the system: the caller hears it was cancelled.
        if (isFinishing) deliver(Returned.Result(RESULT_CANCELED, null))
        super.onDestroy()
    }

    private fun deliver(returned: Returned) {
        key?.let { pending.remove(it)?.invoke(returned) }
        key = null
        if (!isFinishing) finish()
        @Suppress("DEPRECATION")
        overridePendingTransition(0, 0)
    }

    internal companion object {
        private const val KEY = "com.tokamak.plugins.files.KEY"
        private const val REQUEST = "com.tokamak.plugins.files.REQUEST"
        private const val REQUEST_CODE = 1

        private val pending = ConcurrentHashMap<String, (Returned) -> Unit>()

        /** Opens [request] from [from], and calls [returned] once with what came back. Call on the main thread. */
        fun open(from: Activity, request: Intent, returned: (Returned) -> Unit): () -> Unit {
            val key = UUID.randomUUID().toString()
            pending[key] = returned
            from.startActivity(
                Intent(from, TokamakFilesActivity::class.java)
                    .putExtra(KEY, key)
                    .putExtra(REQUEST, request),
            )
            @Suppress("DEPRECATION")
            from.overridePendingTransition(0, 0)
            return { pending.remove(key) }
        }
    }
}
