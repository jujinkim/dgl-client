package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.*
import kim.jujin.dglc.ClientConnection
import kim.jujin.dglc.core.t
import kotlinx.serialization.json.*

/** What a comparison was opened for. Another project or connection never receives it. */
internal data class ImportTarget(val host: String, val project: String, val client: ClientConnection, val generation: Long)

/** One pinned comparison. Its values never change, only whether they can still be applied. */
internal class ImportReview(val target: ImportTarget, source: VibeImport) {
    var source by mutableStateOf(source)
    var rechecking by mutableStateOf(false)
    /** The request that the host is saving. */
    var receipt by mutableStateOf<String?>(null)
    /** Why this comparison is over. It stays that way even if the old state returns. */
    var problem by mutableStateOf("")
    val scroll = ScrollState(0)
}

/** The page over Models & roles that copies another project's agents, first its list of projects. */
internal class SetupImport {
    var review by mutableStateOf<ImportReview?>(null)
    val saving get() = review?.receipt != null
    val scroll = ScrollState(0)
}

private fun VibeMemory.importTarget(): ImportTarget? {
    val client = source(host) ?: return null
    val project = project ?: return null
    if (onHome || loadingPage || !overview.connected || !overview.installed) return null
    return ImportTarget(host, project.id, client, client.generation)
}

internal fun VibeMemory.reviewImport(id: String) {
    val page = setupImport?.takeIf { it.review == null } ?: return
    val target = importTarget() ?: return
    page.review = ImportReview(target, overview.imports.find { it.project == id } ?: return)
}

private fun VibeMemory.canApply(review: ImportReview, checking: Boolean = review.target.client.status.value.checking) =
    setupImport?.review === review && review.problem.isEmpty() && review.receipt == null && review.source.ready &&
        !checking && !review.rechecking && canSubmit && importTarget() == review.target

internal fun VibeMemory.importRecheck(id: String) =
    setupImport?.review?.takeIf { it.target.host == id && it.rechecking }

internal fun VibeMemory.applyImport(review: ImportReview) {
    if (!canApply(review)) return
    // The token names what was compared, so an unrelated change may raise the version meanwhile.
    val source = review.source
    val request = command("importSettings", "source" to source.project, "token" to source.token, "confirmed" to true)
    review.receipt = submit(request) { code ->
        when (code) {
            "NotReady" -> {
                review.rechecking = true
                review.showNotice()
                refresh++
            }
            "StaleGeneration", "InvalidArgument" -> review.end(t("vibe.stale"))
            "Closed" -> review.end(t("vibe.offline"))
            "Protocol" -> review.end(t("vibe.protocol"))
            else -> review.end(t("vibe.uncertain"))
        }
    }
}

private fun ImportReview.end(reason: String) {
    rechecking = false
    receipt = null
    problem = reason
    showNotice()
}

// The reason stands above the values, which may be scrolled away.
private fun ImportReview.showNotice() { scroll.dispatchRawDelta(-scroll.value.toFloat()) }

/** Follows every accepted snapshot of the host. A failed or lost copy is never sent again. */
internal fun VibeMemory.refreshImport(id: String) {
    val review = setupImport?.review?.takeIf { it.target.host == id && it.problem.isEmpty() } ?: return
    val state = overview
    val same = importTarget() == review.target
    val receipt = review.receipt
    if (receipt != null) {
        when {
            !same -> review.end(t("vibe.uncertain"))
            state.busy -> return
            state.error.isNotEmpty() -> review.end(state.error)
            state.ack == receipt -> setupImport = null
            else -> review.end(t("vibe.uncertain"))
        }
        return
    }
    val shown = review.source
    val latest = state.imports.find { same && it.project == shown.project && it.token == shown.token }
    if (latest == null) {
        review.end(t("vibe.stale"))
        return
    }
    if (review.rechecking) review.rechecking = review.target.client.status.value.checking
    // A check of an agent may finish without changing either side of the comparison.
    review.source = shown.copy(ready = latest.ready, notice = latest.notice,
        items = shown.items.zip(latest.items) { item, update -> item.copy(error = update.error) })
    if (shown.ready && !latest.ready) review.showNotice()
}

@Composable internal fun VibeMemory.SetupImportPage(page: SetupImport, narrow: Boolean) {
    val review = page.review
    val checking = review?.target?.client?.status?.collectAsState()?.value?.checking == true
    val title = t("vibe.import_project")
    Column(Modifier.fillMaxSize().semantics { paneTitle = review?.source?.name ?: title }) {
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(review?.scroll ?: page.scroll).padding(VibeInset),
            verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (review == null) Sources() else Comparison(page, review, narrow, checking)
        }
        HorizontalDivider()
        FlowRow(Modifier.fillMaxWidth().padding(horizontal = VibeInset), horizontalArrangement = Arrangement.End,
            itemVerticalAlignment = Alignment.CenterVertically) {
            if (page.saving) Box(Modifier.heightIn(min = VibeTarget), contentAlignment = Alignment.Center) {
                Text(t("agent.saving"), Modifier.semantics { liveRegion = LiveRegionMode.Polite }, fontSize = 14.sp)
            } else {
                VAction(t("vibe.cancel")) { setupImport = null }
                if (review != null) VAction(t("vibe.import_apply"), style = VActionStyle.Primary,
                    enabled = canApply(review, checking), maxLines = 2) { applyImport(review) }
            }
        }
    }
}

@Composable private fun Note(text: String, modifier: Modifier = Modifier, color: androidx.compose.ui.graphics.Color =
    MaterialTheme.colorScheme.onSurfaceVariant) = Text(text, modifier, fontSize = 13.sp, lineHeight = 18.sp, color = color)

@Composable private fun VibeMemory.Sources() {
    when {
        importTarget() == null -> Note(t(if (overview.connected) "vibe.stale" else "vibe.offline"))
        overview.imports.isEmpty() -> Note(t("vibe.import_empty"))
        else -> {
            Note(t("vibe.import_note"))
            for (source in overview.imports) SourceRow(source, true) { reviewImport(source.project) }
        }
    }
}

/** Projects may share a name, so the whole path is always readable. */
@Composable private fun SourceRow(source: VibeImport, closed: Boolean, enabled: Boolean = true, click: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    Row(Modifier.fillMaxWidth().heightIn(min = VibeTarget).background(colors.surfaceContainer)
        .clickable(enabled = enabled, role = Role.Button, onClickLabel = if (closed) null else t("common.back"), onClick = click)
        .padding(VibeInset, 8.dp), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Column(Modifier.weight(1f)) {
            Text(source.name, fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold)
            Text(source.path, fontSize = 12.sp, lineHeight = 17.sp, color = colors.onSurfaceVariant)
        }
        if (enabled) UiGlyph(if (closed) UiIcons.chevronRight else UiIcons.chevronDown)
    }
}

@Composable private fun VibeMemory.Comparison(page: SetupImport, review: ImportReview, narrow: Boolean, checking: Boolean) {
    val colors = MaterialTheme.colorScheme
    val source = review.source
    SourceRow(source, false, enabled = !page.saving) { page.review = null }
    val notice = when {
        review.problem.isNotEmpty() -> review.problem
        importTarget() != review.target -> t(if (overview.connected) "vibe.stale" else "vibe.offline")
        source.notice.isNotEmpty() -> source.notice
        !page.saving && (review.rechecking || overview.busy || checking) -> t("vibe.busy")
        else -> ""
    }
    val failed = review.problem.isNotEmpty() || source.items.any { it.error.isNotEmpty() }
    if (!overview.connected && notice != t("vibe.offline")) Note(t("vibe.offline"))
    if (notice.isNotEmpty()) Note(notice, Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        if (failed) colors.error else colors.primary)
    Note(t("vibe.import_note"))
    for (item in source.items) ImportItem(item, narrow)
}

private fun VibeImportItem.label() = when (kind) {
    "main" -> t("vibe.main")
    "level" -> t("vibe.collaboration")
    "fallback" -> "${t("vibe.fallback")}  $name"
    else -> "${t("vibe.role")}  ·  $name"
}

internal fun importValue(value: JsonElement): String = when (value) {
    is JsonNull -> t("vibe.import_unset")
    is JsonPrimitive -> value.intOrNull?.let { "$it  ${t(levelName(it))}" } ?: value.content
    else -> buildString {
        append(value.profile())
        if (value.str("effort").isEmpty()) append(" · ${t("vibe.default")}")
        if (value.str("prompt").isNotEmpty()) append("\n${t("vibe.role_prompt")} · ${value.str("prompt")}")
    }
}

/** Read as one element, so the state is always heard together with both values. */
@Composable private fun ImportItem(item: VibeImportItem, narrow: Boolean) {
    val colors = MaterialTheme.colorScheme
    val (status, color) = when (item.state) {
        "added" -> "vibe.import_added" to colors.primary
        "changed" -> "vibe.import_changed" to colors.primary
        "removed" -> "vibe.import_removed" to colors.error
        else -> "vibe.import_kept" to colors.onSurfaceVariant
    }
    @Composable fun side(caption: String, value: JsonElement, modifier: Modifier) = Column(modifier) {
        Text(t(caption), fontSize = 12.sp, lineHeight = 17.sp, color = colors.onSurfaceVariant)
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            AgentLogo(value.str("agent"))
            Text(importValue(value), fontSize = 14.sp, lineHeight = 19.sp)
        }
    }
    VGroup(Modifier.semantics(mergeDescendants = true) {}, edge = if (item.state == "kept") colors.outlineVariant else color) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(item.label(), Modifier.weight(1f), fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold)
            Text(t(status), fontSize = 13.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold, color = color)
        }
        if (narrow) {
            side("vibe.import_current", item.current, Modifier.fillMaxWidth())
            side("vibe.import_next", item.next, Modifier.fillMaxWidth())
        } else Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            side("vibe.import_current", item.current, Modifier.weight(1f))
            side("vibe.import_next", item.next, Modifier.weight(1f))
        }
        if (item.error.isNotEmpty()) Note(item.error, color = colors.error)
    }
}
