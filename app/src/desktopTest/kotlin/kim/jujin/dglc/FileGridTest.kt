package kim.jujin.dglc

import java.time.ZoneOffset
import kotlin.test.*

class FileGridTest {
    @Test fun gridCellsMarkFoldersAndSizeOnlyFiles() {
        val folder = FileEntry("src", directory = true, regular = false, size = 4096, modified = 1_700_000_000)
        assertEquals("📁 src", folder.label)
        assertEquals("—", folder.sizeLabel)
        assertEquals("2023-11-14 22:13", folder.modifiedLabel(ZoneOffset.UTC))
        val file = folder.copy(directory = false, regular = true, modified = null)
        assertEquals("src", file.label)
        assertEquals("4.0 KB", file.sizeLabel)
        assertEquals("", file.modifiedLabel(ZoneOffset.UTC))
        assertEquals("", file.copy(size = null).sizeLabel)
        assertEquals(listOf("0 B", "1023 B", "1.5 KB", "10 MB", "5.0 TB"),
            listOf(0L, 1023L, 1536L, 10L * 1024 * 1024, 5L shl 40).map(::byteSize))
    }
}
