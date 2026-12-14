package jensen.poem.cap.sandbox

import androidx.annotation.Keep

/** Android's public Os API lacks renameat2(RENAME_NOREPLACE). Never emulate it with check/rename. */
@Keep
internal object PoemFileSystem {
    init { System.loadLibrary("poemfs") }

    /** Returns errno, or zero. Names are UTF-8 bytes, preserving non-BMP attachment filenames. */
    external fun renameNoReplace(fromDirectory: Int, from: ByteArray, toDirectory: Int, to: ByteArray): Int
}
