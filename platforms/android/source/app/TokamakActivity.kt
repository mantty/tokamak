package com.tokamak.runtime

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.os.SystemClock
import android.util.Log
import android.view.ViewGroup
import android.os.Build
import android.view.WindowInsets
import android.webkit.WebView
import android.window.OnBackInvokedDispatcher
import android.widget.FrameLayout
import androidx.webkit.WebViewFeature

private const val TAG = "tokamak"
// A renderer lost more often than this in the window closes the window instead of recreating it.
private const val RENDERER_LOSS_LIMIT = 3
private const val RENDERER_LOSS_WINDOW_MS = 60_000L
private const val FAILED =
    "<!doctype html><title>tokamak</title><h1>App failed to start</h1><p>See logcat for details.</p>"
// Closes what the page has open: a listener that cancels the `tokamak:back` event, else the top
// open <dialog>, which is asked to close.
private const val CLOSE_IN_PAGE = """(() => {
  if (!window.dispatchEvent(new Event('tokamak:back', { cancelable: true }))) return true;
  const dialog = [...document.querySelectorAll('dialog[open]')].pop();
  if (!dialog) return false;
  if (typeof dialog.requestClose === 'function') dialog.requestClose();
  else if (dialog.dispatchEvent(new Event('cancel', { cancelable: true }))) dialog.close();
  return true;
})()"""
private const val UNSUPPORTED =
    "<!doctype html><title>tokamak</title><h1>Unsupported WebView</h1>" +
        "<p>This device's WebView cannot serve the app's secure origin.</p>"

/** The tokamak window: shows the app's WebView over the process's runtime. */
class TokamakActivity : Activity() {
    private val tokamak: TokamakApplication
        get() = application as TokamakApplication
    internal lateinit var webView: WebView
        private set
    private var runtime: TokamakRuntime? = null
    private var proxyPort: Int? = null
    private var restoreGeneration = 0L
    private var destroyed = false
    private var splash: TokamakSplash? = null
    private lateinit var files: TokamakFiles

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        tokamak.activity = this
        webView = WebView(this).apply {
            settings.javaScriptEnabled = true
            settings.domStorageEnabled = true
            settings.setSupportMultipleWindows(false)
        }
        files = TokamakFiles(this, tokamak)
        files.attach(webView)
        webView.webChromeClient = TokamakWebChromeClient(tokamak, tokamak.appHost, files)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            onBackInvokedDispatcher.registerOnBackInvokedCallback(
                OnBackInvokedDispatcher.PRIORITY_DEFAULT,
                ::goBack,
            )
        }
        setContentView(webViewContainer())
        splash = TokamakSplash.show(this, tokamak.metadata())
        // A recreated activity or one reopened from Recents carries an intent plugins have had.
        val launchedFromHistory = intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0
        if (savedInstanceState == null && !launchedFromHistory) deliver(intent)
        if (!proxyIsSupported()) {
            show(UNSUPPORTED)
            return
        }
        Thread(::startRuntime, "tokamak-startup").start()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        deliver(intent)
    }

    override fun onResume() {
        super.onResume()
        restoreGeneration += 1
        val generation = restoreGeneration
        runtime?.let { restoreGateway(it, generation) }
    }

    override fun onDestroy() {
        destroyed = true
        if (tokamak.activity === this) tokamak.activity = null
        if (isFinishing) tokamak.permissionRequests.cancel()
        webView.stopLoading()
        webView.destroy()
        super.onDestroy()
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        tokamak.permissionRequests.onRequestPermissionsResult(requestCode)
    }

    @Deprecated("Android 12 and earlier; later versions use the OnBackInvokedCallback")
    override fun onBackPressed() = goBack()

    /** Closes what the page has open, else goes back in its history, else moves the app to the background. */
    private fun goBack() {
        webView.evaluateJavascript(CLOSE_IN_PAGE) { handled ->
            if (destroyed || handled == "true") return@evaluateJavascript
            if (webView.canGoBack()) webView.goBack() else moveTaskToBack(true)
        }
    }

    @Deprecated("The platform Activity has no Activity Result API")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (!files.onActivityResult(requestCode, resultCode, data)) {
            super.onActivityResult(requestCode, resultCode, data)
        }
    }

    /**
     * Recreates the activity, with a new WebView, once the WebView's renderer is gone. A page that
     * loses its renderer again and again closes the window instead, so it doesn't restart without end.
     */
    internal fun rendererGone() {
        if (destroyed) return
        val now = SystemClock.elapsedRealtime()
        rendererLosses.addLast(now)
        while (rendererLosses.first() < now - RENDERER_LOSS_WINDOW_MS) rendererLosses.removeFirst()
        if (rendererLosses.size > RENDERER_LOSS_LIMIT) {
            Log.e(TAG, "the WebView's renderer was lost ${rendererLosses.size} times in a minute; closing the window")
            rendererLosses.clear()
            finish()
            return
        }
        Log.w(TAG, "the WebView's renderer is gone; recreating the window")
        recreate()
    }

    private fun deliver(intent: Intent) {
        tokamak.plugins.values.forEach { it.onIntent(intent) }
    }

    private fun startRuntime() {
        val started = runCatching { tokamak.runtime }
        runOnUiThread { finishStart(started) }
    }

    private fun finishStart(started: Result<TokamakRuntime>) {
        if (destroyed) return
        val runtime = started.getOrElse { error ->
            Log.e(TAG, "tokamak failed to start", error)
            show(FAILED)
            return
        }
        this.runtime = runtime
        proxyPort = runtime.port
        TokamakProxy.route(this, tokamak.appHost, runtime.port) { load(runtime) }
    }

    /** Waits for the gateway and re-routes the proxy once its port moved. */
    private fun restoreGateway(runtime: TokamakRuntime, generation: Long) {
        Thread {
            val result = runCatching { runtime.restoreGateway() }
            runOnUiThread {
                if (
                    destroyed ||
                    this.runtime !== runtime ||
                    generation != restoreGeneration
                ) return@runOnUiThread
                result
                    .onSuccess { port ->
                        if (port != proxyPort) {
                            proxyPort = port
                            TokamakProxy.route(this, tokamak.appHost, port) { load(runtime) }
                        }
                    }
                    .onFailure { error ->
                        Log.w(TAG, "tokamak gateway could not recover", error)
                    }
            }
        }.start()
    }

    private fun load(runtime: TokamakRuntime) {
        if (destroyed) return
        webView.webViewClient =
            TokamakWebViewClient(this, tokamak.appHost, runtime, ::pageFinished, ::rendererGone)
        webView.loadUrl("https://${tokamak.appHost}/")
    }

    private fun proxyIsSupported(): Boolean =
        WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE) &&
            WebViewFeature.isFeatureSupported(WebViewFeature.PROXY_OVERRIDE_REVERSE_BYPASS)

    private fun show(html: String) {
        removeSplash()
        webView.loadData(html, "text/html", "utf-8")
    }

    /** Removes the splash at the WebView's next frame, which shows the loaded page. */
    private fun pageFinished() {
        if (splash == null) return
        webView.postVisualStateCallback(0, object : WebView.VisualStateCallback() {
            override fun onComplete(requestId: Long) = removeSplash()
        })
    }

    private fun removeSplash() {
        splash?.remove()
        splash = null
    }

    private fun webViewContainer(): FrameLayout =
        FrameLayout(this).apply {
            addView(
                webView,
                FrameLayout.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.MATCH_PARENT,
                ),
            )
            setOnApplyWindowInsetsListener { view, insets ->
                val bars = insets.getInsets(WindowInsets.Type.systemBars())
                view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
                insets
            }
        }

    private companion object {
        /** When the renderer was lost, across the activities that replace each other. */
        val rendererLosses = ArrayDeque<Long>()
    }
}
