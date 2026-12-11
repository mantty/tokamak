package com.tokamak.plugins.files

import com.tokamak.runtime.TokamakExporter
import com.tokamak.runtime.TokamakExports

object FilesExports : TokamakExports<TokamakFilesPlugin> {
    override fun exports(e: TokamakExporter<TokamakFilesPlugin>) {
        e.call(
            TokamakFilesPlugin::pick,
            doc = "Opens the system picker for files of the `accept` types, one or with `multiple` several; none when cancelled.",
        )
        e.call(TokamakFilesPlugin::takePhoto, doc = "Opens the camera app to take one photo; null when cancelled.")
        e.call(TokamakFilesPlugin::read, doc = "The contents of the chosen file `id`, which the plugin then forgets.")
        e.call(
            TokamakFilesPlugin::open,
            doc = "Saves `file`, named `name`, and opens it in an app for `type`, else offers it to share.",
        )
    }
}
