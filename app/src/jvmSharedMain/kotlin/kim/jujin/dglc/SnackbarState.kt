package kim.jujin.dglc

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow

sealed class SnackbarDuration(val millis: kotlin.Long?) {
    data object Short : SnackbarDuration(3_000)
    data object Normal : SnackbarDuration(5_000)
    data object Long : SnackbarDuration(10_000)
    data object Indefinite : SnackbarDuration(null)
    /** Zero expires immediately; indefinite display uses the explicit preset. */
    data class Millis(val value: kotlin.Long) : SnackbarDuration(value) {
        init { require(value >= 0) { "Snackbar duration must not be negative" } }
    }
}

enum class NoticeRecovery { Network, Input }

enum class IssueSeverity { Caution, Warning }

data class GeneralNotice(val id: Long, val at: Long, val host: String, val message: String, val severity: IssueSeverity)

class GeneralNotifications {
    private val mutable = MutableStateFlow<List<GeneralNotice>>(emptyList())
    val recent = mutable.asStateFlow()
    private val read = MutableStateFlow(0L)
    val readThrough = read.asStateFlow()
    @Synchronized fun add(host: String, message: SnackbarMessage) {
        val next = (mutable.value.firstOrNull()?.id ?: 0L) + 1
        mutable.value = listOf(GeneralNotice(next, System.currentTimeMillis(), host, message.message, message.severity)) + mutable.value.take(99)
    }
    @Synchronized fun markRead(id: Long) { read.value = maxOf(id, read.value) }
}

data class SnackbarMessage(val id: Long, val message: String, val duration: SnackbarDuration, val startedAtNanos: Long,
    val severity: IssueSeverity, val pending: NoticeRecovery?, val resolved: Boolean = false) {
    fun remainingFraction(nowNanos: Long): Float? = duration.millis?.takeIf { pending == null }?.let { ms ->
        if (ms == 0L) 0f else
            (1.0 - (nowNanos - startedAtNanos).coerceAtLeast(0).toDouble() / 1_000_000.0 / ms).coerceIn(0.0, 1.0).toFloat()
    }
}

/** Connection-owned state; UI frames advance only the currently displayed gauge. */
class SnackbarState(private val clock: () -> Long = System::nanoTime) {
    private val mutable = MutableStateFlow<SnackbarMessage?>(null)
    val current = mutable.asStateFlow()
    private var nextId = 0L

    @Volatile internal var onShow: ((SnackbarMessage) -> Unit)? = null
    @Synchronized fun show(message: String, duration: SnackbarDuration = SnackbarDuration.Normal,
        severity: IssueSeverity = IssueSeverity.Caution, pending: NoticeRecovery? = null) {
        val next = SnackbarMessage(++nextId, message, duration, clock(), severity, pending)
        onShow?.invoke(next)
        mutable.value = next
    }

    @Synchronized fun resolve(recovery: NoticeRecovery) {
        val issue = mutable.value ?: return
        if (issue.pending == recovery) mutable.value = issue.copy(pending = null, resolved = true, startedAtNanos = clock())
    }

    fun show(message: String, durationMs: Long) = show(message, SnackbarDuration.Millis(durationMs))

    @Synchronized fun dismiss(id: Long) {
        if (mutable.value?.id == id) mutable.value = null
    }

    @Synchronized fun remainingFraction(id: Long): Float? =
        mutable.value?.takeIf { it.id == id }?.remainingFraction(clock())

    /** Expiry and progress use one clock. An old UI effect cannot expire its replacement. */
    @Synchronized fun tick(id: Long): Float? {
        val message = mutable.value?.takeIf { it.id == id } ?: return null
        return message.remainingFraction(clock()).also { if (it != null && it <= 0f) mutable.value = null }
    }
}
