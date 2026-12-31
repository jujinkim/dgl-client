package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kim.jujin.dglc.core.*
import kotlinx.serialization.json.*

/** Levels in the order of their number, each with its name and explanation. */
private val levels = listOf("vibe.level_0" to "vibe.level_0_hint", "vibe.level_1" to "vibe.level_1_hint",
    "vibe.level_2" to "vibe.level_2_hint", "vibe.level_3" to "vibe.level_3_hint")

internal fun levelName(level: Int) = levels[level.coerceIn(levels.indices)].first

internal fun collaborationLevel(settings: JsonElement?) = when {
    settings.str("orchestrate") != "true" -> if (settings.str("native") == "true") 3 else 0
    settings.str("discuss") != "true" -> 1
    else -> 2
}

/** Whether this CLI can work with agents of its own inside one request. */
private fun nativeAgents(profile: JsonElement?) = profile.str("agent") in setOf("Claude", "Codex")

/** Without roles the main agent works alone, and a discussion needs two of them. */
private fun roles(settings: JsonElement?) = (settings.getField("roles") as? JsonObject).orEmpty()

/** The logo stands beside the agent's name, so it has no description of its own. */
@Composable internal fun AgentLogo(name: String, size: Dp = 16.dp) {
    if (name.isNotEmpty()) Icon(LauncherIcons.agent(name), null, Modifier.size(size), tint = LocalContentColor.current)
}

@Composable private fun Member(role: String, agent: String) = Row(verticalAlignment = Alignment.CenterVertically,
    horizontalArrangement = Arrangement.spacedBy(4.dp)) {
    AgentLogo(agent, 14.dp)
    Text(role, fontSize = 12.sp, lineHeight = 17.sp, fontWeight = FontWeight.SemiBold)
    VLabel(agentName(agent))
}

@Composable internal fun VibeMemory.TeamChip(narrow: Boolean) {
    val name = t(levelName(level))
    val available = minOf(roles(project?.settings).size, 2)
    val native = level == 3
    val active = if (native) nativeAgents(composerChoice) else minOf(level, available) > 0
    val mode = when {
        level == 0 -> name
        available == 0 && !native -> t("vibe.no_roles")
        narrow -> "$level"
        else -> "$level · $name"
    }
    VAction("${t("vibe.team")} $mode", active, Modifier.widthIn(max = 148.dp).semantics {
        contentDescription = t("vibe.orchestrate")
        stateDescription = if (level > 0 && available == 0 && !native) "$name · $mode" else name
    }, maxLines = 2) { go(VibeScreen.Team) }
}

/** The project's default in settings, or the open chat's own level above the composer. */
@Composable internal fun VibeMemory.TeamChoices(forProject: Boolean, yolo: Boolean) {
    val config = project?.settings
    val current = if (forProject) collaborationLevel(config) else level
    val main = if (forProject) config.getField("main") else composerChoice
    val version = overview.version
    val colors = MaterialTheme.colorScheme
    Column(Modifier.fillMaxWidth().selectableGroup(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        levels.forEachIndexed { index, (name, hint) ->
            val chosen = index == current
            if (index == 3 && !chosen && !nativeAgents(main)) return@forEachIndexed
            Row(Modifier.fillMaxWidth().heightIn(min = VibeTarget)
                .background(if (chosen) colors.secondaryContainer else colors.surfaceContainer)
                .border(1.dp, if (chosen) colors.primary else colors.outlineVariant)
                .selectable(chosen, enabled = canSubmit, role = Role.RadioButton) {
                    if (!chosen) {
                        if (forProject) submit(command("collaborate", "level" to index), version) else chooseLevel(index, version)
                    }
                }.padding(8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                RadioButton(chosen, onClick = null, enabled = canSubmit)
                Column(Modifier.weight(1f)) {
                    Text("$index  ${t(name)}", fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold)
                    Text(t(hint), fontSize = 13.sp, lineHeight = 18.sp, color = colors.onSurfaceVariant)
                }
            }
        }
        if (current > 0) TeamNote(current, config, main, yolo)
    }
}

/** What happens to a YOLO request beyond its task cap. */
private val caps = listOf(Triple("warn", "vibe.cap_warn", "vibe.cap_warn_hint"),
    Triple("block", "vibe.cap_block", "vibe.cap_block_hint"), Triple("off", "vibe.cap_off", "vibe.cap_off_hint"))

/** The usual limit asks from 16 tasks on, so a lower cap would never matter. */
private val capTasks = listOf(16, 32, 48, 96, 192, 384)

/** The project's ceiling for tasks that one YOLO request adds by itself. */
@Composable internal fun VibeMemory.CapChoices() {
    val (current, tasks) = project?.yoloCap ?: return
    val version = overview.version
    val colors = MaterialTheme.colorScheme
    fun save(mode: String, count: Int) = submit(command("yoloCap", "mode" to mode, "tasks" to count), version)
    HorizontalDivider()
    Text(t("vibe.cap"), fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
    Text(t("vibe.cap_note"), fontSize = 13.sp, lineHeight = 18.sp, color = colors.onSurfaceVariant)
    Column(Modifier.fillMaxWidth().selectableGroup(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        for ((mode, name, hint) in caps) {
            val chosen = mode == current
            Row(Modifier.fillMaxWidth().heightIn(min = VibeTarget)
                .background(if (chosen) colors.secondaryContainer else colors.surfaceContainer)
                .border(1.dp, if (chosen) colors.primary else colors.outlineVariant)
                .selectable(chosen, enabled = canSubmit, role = Role.RadioButton) { if (!chosen) save(mode, tasks) }
                .padding(8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                RadioButton(chosen, onClick = null, enabled = canSubmit)
                Column(Modifier.weight(1f)) {
                    Text(t(name), fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.SemiBold)
                    Text(t(hint), fontSize = 13.sp, lineHeight = 18.sp, color = colors.onSurfaceVariant)
                }
            }
        }
    }
    if (current != "off") FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(VibeGap)) {
        for (count in (capTasks + tasks).distinct().sorted()) {
            VAction(tr("vibe.cap_tasks", count), count == tasks, enabled = canSubmit) {
                if (count != tasks) save(current, count)
            }
        }
    }
}

/** Say what a level costs and whose limits it uses where it is chosen. */
@Composable private fun VibeMemory.TeamNote(level: Int, config: JsonElement?, main: JsonElement?, yolo: Boolean) {
    val roles = roles(config)
    val native = level == 3
    val warning = when {
        native -> null
        roles.isEmpty() -> "vibe.team_empty"
        level > 1 && roles.size < 2 -> "vibe.team_single"
        else -> null
    }
    val colors = MaterialTheme.colorScheme
    VGroup(edge = colors.primary) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            UiGlyph(UiIcons.info, tint = colors.primary)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                @Composable fun line(key: String) = Text(t(key), fontSize = 13.sp, lineHeight = 18.sp)
                if (warning != null) line(warning)
                if (native && nativeAgents(main)) {
                    line("vibe.team_native")
                    line("vibe.team_native_cost")
                } else if (native) {
                    line("vibe.team_native_missing")
                } else if (roles.isNotEmpty()) {
                    line("vibe.team_cost")
                    if (level > 1 && roles.size > 1) line("vibe.team_cost_talk")
                    line(if (yolo || config.str("autoPlan") == "true") "vibe.team_auto" else "vibe.team_ask")
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Member(t("vibe.main"), main.str("agent"))
                        roles.forEach { (role, profile) -> Member(role, profile.str("agent")) }
                    }
                }
                if (warning != null) VAction(t("vibe.models_roles"), true) { showCategory(VibeCategory.ModelsRoles) }
            }
        }
    }
}

private fun VibeMessage.tag(x: VibeExchange) = t(when (role) {
    "delegate" -> "vibe.delegated"
    "report" -> "vibe.reported"
    "discuss" -> "vibe.discussion"
    else -> if (x.turn > 1) "vibe.reply" else "vibe.opinion"
})

/** One card for each instruction, report, topic and statement. Answers are indented below. */
@Composable internal fun ExchangeCard(message: VibeMessage, x: VibeExchange, modifier: Modifier = Modifier,
                                      actions: @Composable () -> Unit = {}, body: @Composable () -> Unit) {
    val colors = MaterialTheme.colorScheme
    val answer = message.role == "report" || message.role == "statement"
    VGroup(modifier.padding(start = if (answer) 20.dp else 0.dp), edge = if (answer) colors.outlineVariant else colors.primary) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            FlowRow(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(6.dp),
                itemVerticalAlignment = Alignment.CenterVertically) {
                @Composable fun name(agent: String) = Row(verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    AgentLogo(agent, 18.dp)
                    Text(agentName(agent), fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
                }
                name(message.agent)
                if (message.model.isNotEmpty()) VLabel(message.model)
                if (x.peer.isNotEmpty()) {
                    Icon(UiIcons.arrowRight, null, Modifier.size(16.dp), tint = colors.onSurfaceVariant)
                    name(x.peer)
                }
                if (x.role.isNotEmpty()) VLabel(x.role)
            }
            Text(message.tag(x), Modifier.background(colors.secondaryContainer).padding(horizontal = 6.dp, vertical = 1.dp),
                fontSize = 12.sp, lineHeight = 17.sp, maxLines = 1, color = if (answer) colors.onSurface else colors.primary)
            VLabel(timeOf(message.time))
        }
        body()
        if (x.members.isNotEmpty()) FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            x.members.forEach { Member(it.role, it.agent) }
        }
        @Composable fun detail(label: String, value: String) = Text("${t(label)}  $value", fontSize = 12.sp,
            lineHeight = 17.sp, color = colors.onSurfaceVariant)
        if (x.depends.isNotEmpty()) detail("vibe.parents", x.depends.joinToString())
        if (x.done.isNotEmpty()) detail("vibe.criteria", x.done)
        actions()
    }
}

@Composable internal fun ExchangeExcerpt(text: String) =
    Text(text, fontSize = 14.sp, lineHeight = 20.sp, maxLines = 6, overflow = TextOverflow.Ellipsis)

@Composable internal fun VibeMemory.Exchange(message: VibeMessage, x: VibeExchange) {
    val expanded = toolExpanded(message.seq)
    val long = x.excerpt.isNotEmpty()
    // Tasks of earlier requests are no longer part of the snapshot.
    val task = overview.tasks.find { message.role != "discuss" && it.id == message.task }
    ExchangeCard(message, x, Modifier.padding(VibeInset, 4.dp), actions = {
        if (long || task != null) Row(horizontalArrangement = Arrangement.spacedBy(VibeGap)) {
            if (long) VAction(t(if (expanded) "common.collapse" else "common.expand"), true) { toggleTool(message.seq) }
            if (task != null) VAction(t("vibe.open_task")) {
                showScreen(VibeScreen.Tasks)
                selectTask(task.id)
            }
        }
    }) {
        if (long && !expanded) ExchangeExcerpt(x.excerpt) else Markdown(message.body, message.blocks, message.links)
    }
}
