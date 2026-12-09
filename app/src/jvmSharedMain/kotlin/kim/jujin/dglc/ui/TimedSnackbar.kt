package kim.jujin.dglc.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Snackbar
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.dp
import kim.jujin.dglc.SnackbarState
import kim.jujin.dglc.core.t

@Composable internal fun TimedSnackbar(state: SnackbarState, modifier: Modifier = Modifier) {
    val message by state.current.collectAsState()
    val displayed = message ?: return
    var remaining by remember(state, displayed.id, displayed.pending) { mutableStateOf(state.remainingFraction(displayed.id)) }
    LaunchedEffect(state, displayed.id, displayed.pending) {
        if (displayed.pending == null && displayed.duration.millis != null) {
            do {
                remaining = state.tick(displayed.id)
                if (remaining != null && remaining!! > 0f) kotlinx.coroutines.delay(100)
            } while (remaining != null && remaining!! > 0f)
        }
    }
    if (remaining != null && remaining!! <= 0f) return
    Column(modifier.alpha(if (displayed.resolved || (remaining ?: 1f) <= 0.5f) 0.65f else 1f).widthIn(max = 480.dp).padding(8.dp)) {
        Snackbar(containerColor = MaterialTheme.colorScheme.surfaceContainerHigh,
            contentColor = MaterialTheme.colorScheme.onSurface, action = {
            BorderedButton({ state.dismiss(displayed.id) }) { Text(t("common.close")) }
        }) { Text(displayed.message, color = issueColor(displayed.severity), style = MaterialTheme.typography.bodySmall) }
        remaining?.let { fraction ->
            val color = MaterialTheme.colorScheme.onSurface
            Box(Modifier.fillMaxWidth().height(3.dp)
                .background(MaterialTheme.colorScheme.surfaceContainerHigh).clearAndSetSemantics { }) {
                Box(Modifier.fillMaxSize().background(color.copy(alpha = 0.2f)))
                Box(Modifier.fillMaxWidth(fraction).fillMaxHeight().background(color))
            }
        }
    }
}
