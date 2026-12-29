package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import kim.jujin.dglc.core.t
import kim.jujin.dglc.core.tr
import kim.jujin.dglc.ui.VibeScreen.*
import kotlinx.coroutines.delay

private const val nodeWidth = 136
private const val nodeHeight = 52
private const val columnGap = 44
private const val columnStep = nodeWidth + columnGap
private const val rowStep = nodeHeight + 12
private const val laneStep = 8

internal data class TaskNode(val job: VibeTask, val x: Int, val y: Int)
internal data class TaskLane(val y: Int, val port: Int, val bend: Int)
internal data class TaskEdge(val from: TaskNode, val to: TaskNode, val lane: TaskLane?)
internal data class TaskGraph(
    val nodes: List<TaskNode>,
    val edges: List<TaskEdge>,
    val top: Int,
    val height: Int,
    val viewport: Int,
)

// Destinations arrive left to right. Reuse a lane after its last arrow ends.
// Cap the margins so even a dense plan leaves room for the cards.
private class TaskLanes(private val gridHeight: Int) {
    private val above = IntArray(6)
    private val below = IntArray(6)
    var top = 16
    var bottom = 8

    fun route(from: TaskNode, to: TaskNode): TaskLane? {
        if (to.x - from.x <= columnStep) return null
        val up = above.indexOfFirst { it <= from.x }
        val down = below.indexOfFirst { it <= from.x }
        val middle = (from.y + to.y + nodeHeight) / 2
        val over = when {
            up == down -> middle <= gridHeight / 2
            up < 0 -> false
            down < 0 -> true
            else -> middle + up * laneStep <= gridHeight - middle + down * laneStep
        }
        val ends = if (over) above else below
        val next = if (over) up else down
        val index = if (next < 0) ends.lastIndex else next
        ends[index] = to.x
        val distance = 12 + index * laneStep
        if (over) top = maxOf(top, distance + 6) else bottom = maxOf(bottom, distance + 6)

        // Keep the center for adjacent arrows. Let the outer curves turn
        // closer to the card so parallel approaches stay apart.
        val offset = if (index == 0) 10 else 19
        return TaskLane(
            y = if (over) -distance else gridHeight + distance,
            port = if (over) -offset else offset,
            bend = maxOf(12, 26 - 6 * index),
        )
    }
}

// Names in depends are local to this proposal. All actions use the durable job ID instead.
internal fun taskGraph(tasks: List<VibeTask>, round: Int): TaskGraph {
    val stages = tasks.filter { it.kind == "work" && it.round == round }
        .groupBy { it.stage }.toSortedMap().values
    val rows = stages.maxOfOrNull { it.size } ?: 0
    val nodes = stages.flatMapIndexed { column, jobs ->
        val offset = (rows - jobs.size) * rowStep / 2
        jobs.mapIndexed { row, job -> TaskNode(job, 8 + column * columnStep, offset + row * rowStep) }
    }
    val byName = nodes.associateBy { it.job.spec.id }
    val gridHeight = (nodes.maxOfOrNull { it.y } ?: 0) + nodeHeight
    val lanes = TaskLanes(gridHeight)
    val edges = nodes.flatMap { node ->
        // Route the innermost span first when several arrows end together.
        node.job.spec.depends.mapNotNull(byName::get).sortedByDescending { it.x }
            .map { from -> TaskEdge(from, node, lanes.route(from, node)) }
    }
    val padding = lanes.top + lanes.bottom
    // Keep three rows and their outermost curves visible before scrolling.
    val viewport = maxOf(224, padding + nodeHeight + 2 * rowStep)
    return TaskGraph(nodes, edges.sortedBy { it.lane != null }, lanes.top, padding + gridHeight, viewport)
}

private val VibeTask.label get() = when (kind) {
    "plan" -> t("vibe.plan")
    "propose" -> t("vibe.proposal")
    "review" -> t("vibe.review")
    "main" -> t("vibe.main")
    else -> "${spec.id}  ${spec.goal}"
}

@Composable private fun TaskStatus(job: VibeTask) {
    if (job.skipped.isEmpty()) VStatus(job.status)
    else Text("↷ ${job.skipped}", fontSize = 12.sp, lineHeight = 17.sp, maxLines = 1,
        overflow = TextOverflow.Ellipsis, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

private fun VibeTask.summary(next: List<String>, connected: Boolean): String {
    val fields = buildList {
        if (kind == "work") add("${t("vibe.round")} $round")
        add("${t("vibe.model")}  ${profile.profile()}")
        origin.profile().takeIf(String::isNotEmpty)?.let { add(tr("vibe.fallback_from", it)) }
        if (spec.role.isNotEmpty()) add("${t("vibe.role")}  ${spec.role}")
        val effective = access.ifEmpty { spec.access }
        if (effective.isNotEmpty()) add("${t("vibe.access")}  ${t(if (effective == "read") "vibe.read" else "vibe.write")}")
    }
    return buildList {
        add(fields.joinToString("  ·  "))
        if (spec.depends.isNotEmpty()) add("${t("vibe.parents")}  ${spec.depends.joinToString()}")
        if (next.isNotEmpty()) add("${t("vibe.children")}  ${next.joinToString()}")
        if (connected) when (wait) {
            "depends" -> add(t("vibe.depends"))
            "writer" -> add(t("vibe.writer"))
            "review" -> add(t("vibe.wait_review"))
            "slots" -> add(t("vibe.slots"))
            "approval" -> add(t("vibe.waiting"))
            "question" -> add(t("vibe.question"))
            "permission" -> add(t("vibe.permission"))
            else -> if (wait.isNotEmpty()) add(wait)
        }
    }.joinToString("\n")
}

// Only this text recomposes each second. The list, graph and log filters
// retain their snapshot, and a finished or off-screen interval owns no clock.
@Composable private fun VibeTimeLine.currentText(): String {
    if (sinceMs == null) return text
    val now by produceState(System.currentTimeMillis(), sinceMs) {
        while (true) {
            value = System.currentTimeMillis()
            delay(1000)
        }
    }
    return display(now)
}

@Composable internal fun TimingLines(lines: List<VibeTimeLine>) {
    Column(Modifier.fillMaxWidth()) {
        for (line in lines) Text(line.currentText(), fontSize = 13.sp, lineHeight = 18.sp)
    }
}

@Composable private fun TimingHeader(timing: VibeTiming) {
    var expanded by remember(timing.run) { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth().padding(horizontal = VibeInset)) {
        if (timing.steps.isEmpty()) {
            Text(timing.summary.currentText(), Modifier.padding(vertical = 8.dp), fontSize = 13.sp)
        } else {
            val label = (if (expanded) "▾ " else "▸ ") + timing.summary.currentText()
            VAction(label, expanded, Modifier.fillMaxWidth(), maxLines = 3) { expanded = !expanded }
            if (expanded) TimingLines(timing.steps)
        }
    }
}

internal fun VibeTask.details(target: String) = buildList {
    if (spec.paths.isNotEmpty()) {
        val root = listOf(target, spec.target).filter { it.isNotBlank() && it != "." }
        val paths = (root + spec.paths.joinToString()).joinToString(" / ")
        add("${t("vibe.paths")}  $paths")
    }
    if (cwd.isNotEmpty()) add(cwd)
    if (spec.done.isNotEmpty()) add("${t("vibe.criteria")}  ${spec.done}")
    if (files.isNotEmpty()) add("${t("vibe.changes")}  ${files.joinToString()}")
}.joinToString("\n")

@Composable private fun DependencyGraph(graph: TaskGraph, current: String, choose: (String) -> Unit) {
    val colors = MaterialTheme.colorScheme
    val shape = RoundedCornerShape(6.dp)
    val width = graph.nodes.maxOf { it.x } + nodeWidth + 8
    Box(Modifier.fillMaxWidth().heightIn(max = graph.viewport.dp)
        .horizontalScroll(rememberScrollState()).verticalScroll(rememberScrollState())) {
        Box(Modifier.size(width.dp, graph.height.dp).drawBehind {
            val path = Path()
            val separation = Stroke(5.dp.toPx())
            // Paint the selected branch last. Bend only in the gaps between cards.
            for (active in listOf(false, true)) {
                val stroke = Stroke(if (active) 2.dp.toPx() else 1.25.dp.toPx())
                for ((from, node, lane) in graph.edges) {
                    if ((from.job.id == current || node.job.id == current) != active) continue
                    path.rewind()
                    val center = graph.top + nodeHeight / 2 + (lane?.port ?: 0)
                    val x = (from.x + nodeWidth).dp.toPx()
                    val y = (from.y + center).dp.toPx()
                    val end = node.x.dp.toPx()
                    val to = (node.y + center).dp.toPx()
                    path.moveTo(x, y)
                    if (lane != null) {
                        val via = (graph.top + lane.y).dp.toPx()
                        val gap = columnGap.dp.toPx()
                        val bend = lane.bend.dp.toPx()
                        path.cubicTo(x + bend, y, x + bend, via, x + gap, via)
                        path.lineTo(end - gap, via)
                        path.cubicTo(end - bend, via, end - bend, to, end - 6.dp.toPx(), to)
                        // A small break in the line underneath distinguishes a crossing from a join.
                        drawPath(path, colors.surface, style = separation)
                    } else {
                        path.cubicTo(x + 22.dp.toPx(), y, end - 22.dp.toPx(), to, end - 6.dp.toPx(), to)
                    }
                    path.lineTo(end - 2.dp.toPx(), to)
                    path.moveTo(end - 7.dp.toPx(), to - 4.dp.toPx())
                    path.lineTo(end - 2.dp.toPx(), to)
                    path.lineTo(end - 7.dp.toPx(), to + 4.dp.toPx())
                    drawPath(path, if (active) colors.primary else colors.outline, style = stroke)
                }
            }
        }) {
            for (node in graph.nodes) key(node.job.id) {
                val job = node.job
                val active = current == job.id
                Column(Modifier.offset(node.x.dp, (graph.top + node.y).dp).size(nodeWidth.dp, nodeHeight.dp)
                    .background(if (active) colors.secondaryContainer else colors.surfaceContainer, shape)
                    .border(1.dp, if (active) colors.primary else colors.outlineVariant, shape)
                    .semantics { selected = active; contentDescription = "${t("vibe.graph")} · ${job.label}" }
                    .clickable(role = Role.Button) { choose(job.id) }.padding(horizontal = 8.dp),
                    verticalArrangement = Arrangement.Center) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        AgentLogo(job.profile.str("agent"), 14.dp)
                        VLabel(job.spec.id, Modifier.widthIn(max = 52.dp).padding(horizontal = 6.dp))
                        TaskStatus(job)
                    }
                    Text(job.spec.goal, fontWeight = FontWeight.SemiBold, fontSize = 13.sp,
                        lineHeight = 17.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }
}

@Composable internal fun VibeMemory.TaskList() {
    val s = overview
    val round = selectedTask?.takeIf { it.kind == "work" }?.round ?: s.tasks.lastOrNull { it.kind == "work" }?.round
    val next = remember(s.tasks) {
        s.tasks.flatMap { job -> job.spec.depends.map { (job.round to it) to job.spec.id } }
            .groupBy({ it.first }, { it.second })
    }
    val list = lists.getOrPut("tasks:$key") { LazyListState() }
    fun choose(id: String) {
        if (!selectTask(id)) return
        val index = s.tasks.indexOfFirst { it.id == id } + s.approvals.size + 1
        val item = list.layoutInfo.visibleItemsInfo.find { it.index == index }
        if (item == null || item.offset < 0 || item.offset + item.size > list.layoutInfo.viewportEndOffset) {
            list.requestScrollToItem(index)
        }
    }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val wide = maxWidth >= 520.dp
        var open by remember(key, wide) { mutableStateOf(wide) }
        LazyColumn(Modifier.fillMaxSize(), state = list) {
            items(s.approvals, key = { it.id }) { ApprovalRequest(it) }
            item {
                s.runTiming?.let { TimingHeader(it) }
                if (round != null) {
                    val label = "${t("vibe.graph")}  ·  ${t("vibe.round")} $round"
                    VAction(label, open, Modifier.fillMaxWidth().padding(horizontal = VibeInset)) { open = !open }
                    if (open) key(s.run, round) {
                        DependencyGraph(remember(s.tasks) { taskGraph(s.tasks, round) }, task, ::choose)
                    }
                }
            }
            items(s.tasks, key = { it.id }) { job ->
                val active = task == job.id
                val colors = MaterialTheme.colorScheme
                Column(Modifier.fillMaxWidth().background(colors.surface)) {
                    Column(Modifier.fillMaxWidth().heightIn(min = VibeTarget)
                        .background(if (active) colors.secondaryContainer else colors.surface)
                        .semantics { selected = active }.clickable(role = Role.Button) { choose(job.id) }
                        .padding(VibeInset, 8.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            AgentLogo(job.profile.str("agent"))
                            TaskStatus(job)
                        }
                        Text(job.label, fontSize = 14.sp, lineHeight = 19.sp, fontWeight = FontWeight.SemiBold)
                        if (active) {
                            Text(job.summary(next[job.round to job.spec.id].orEmpty(), s.connected),
                                fontSize = 13.sp, lineHeight = 18.sp, color = colors.onSurface)
                            s.runTiming?.tasks?.get(job.id)?.let { TimingLines(it) }
                        }
                    }
                    if (active) {
                        VStrip {
                            VAction(t("vibe.logs")) {
                                if (job.id == task) {
                                    logState.tab = 0
                                    showScreen(Logs)
                                }
                            }
                            if (job.status == "proposed" && planApproval != null) {
                                VAction(t("vibe.choose"), enabled = canSubmit && !archived) { pickTaskModel() }
                            }
                        }
                        Column(Modifier.padding(horizontal = 10.dp, vertical = 6.dp)) {
                            val details = job.details(s.target)
                            if (details.isNotEmpty()) Text(details, fontSize = 13.sp, lineHeight = 18.sp)
                            if (job.error.isNotEmpty()) Text(job.error, color = colors.error)
                            if (job.result.isNotEmpty()) {
                                VHeading(t("vibe.result"))
                                Markdown(job.result, job.blocks, job.links)
                            }
                        }
                    }
                }
            }
            items(s.workspaces) { w ->
                VAction("${t("vibe.changes")} · ${w.base.take(8)}", modifier = Modifier.padding(horizontal = VibeInset)) {
                    submit(command("git","workspace" to w.id))
                    if (tabs.wide) docks.explore(Changes, null) else go(Changes)
                }
            }
        }
    }
}
