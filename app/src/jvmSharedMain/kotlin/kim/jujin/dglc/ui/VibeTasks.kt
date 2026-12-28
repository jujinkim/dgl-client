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

private const val nodeWidth = 136
private const val nodeHeight = 52
private const val columnStep = nodeWidth + 44
private const val rowStep = nodeHeight + 12

internal data class TaskNode(val job: VibeTask, val x: Int, val y: Int)
internal data class TaskGraph(val nodes: List<TaskNode>, val edges: List<Pair<TaskNode, TaskNode>>)

// Names in depends are local to this proposal. All actions use the durable job ID instead.
internal fun taskGraph(tasks: List<VibeTask>, round: Int): TaskGraph {
    val stages = tasks.filter { it.kind == "work" && it.round == round }
        .groupBy { it.stage }.toSortedMap().values
    val rows = stages.maxOfOrNull { it.size } ?: 0
    val nodes = stages.flatMapIndexed { column, jobs ->
        val offset = (rows - jobs.size) * rowStep / 2
        jobs.mapIndexed { row, job -> TaskNode(job, 8 + column * columnStep, 16 + offset + row * rowStep) }
    }
    val byName = nodes.associateBy { it.job.spec.id }
    return TaskGraph(nodes, nodes.flatMap { node ->
        node.job.spec.depends.mapNotNull { name -> byName[name]?.let { it to node } }
    })
}

private val VibeTask.label get() = when (kind) {
    "plan" -> t("vibe.plan")
    "propose" -> t("vibe.proposal")
    "review" -> t("vibe.review")
    "main" -> t("vibe.main")
    else -> "${spec.id}  ${spec.goal}"
}

private fun VibeTask.summary(next: List<String>): String {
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
        when (wait) {
            "depends" -> add(t("vibe.depends"))
            "writer" -> add(t("vibe.writer"))
            "review" -> add(t("vibe.review"))
            "slots" -> add(t("vibe.slots"))
            "approval" -> add(t("vibe.waiting"))
            "question" -> add(t("vibe.question"))
            "permission" -> add(t("vibe.permission"))
        }
    }.joinToString("\n")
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
    val height = graph.nodes.maxOf { it.y } + nodeHeight + 8
    Box(Modifier.fillMaxWidth().heightIn(max = 224.dp)
        .horizontalScroll(rememberScrollState()).verticalScroll(rememberScrollState())) {
        Box(Modifier.size(width.dp, height.dp).drawBehind {
            // Paint the selected branch last. Long edges pass above intervening stages.
            for (active in listOf(false, true)) {
                val path = Path()
                for ((from, node) in graph.edges) {
                    if ((from.job.id == current || node.job.id == current) != active) continue
                    val x = (from.x + nodeWidth).dp.toPx()
                    val y = (from.y + nodeHeight / 2).dp.toPx()
                    val end = node.x.dp.toPx()
                    val to = (node.y + nodeHeight / 2).dp.toPx()
                    path.moveTo(x, y)
                    if (node.x - from.x > columnStep) {
                        path.lineTo(x + 10.dp.toPx(), y)
                        path.lineTo(x + 10.dp.toPx(), 6.dp.toPx())
                        path.lineTo(end - 14.dp.toPx(), 6.dp.toPx())
                        path.lineTo(end - 14.dp.toPx(), to)
                    } else {
                        path.cubicTo(x + 22.dp.toPx(), y, end - 22.dp.toPx(), to, end - 6.dp.toPx(), to)
                    }
                    path.lineTo(end - 2.dp.toPx(), to)
                    path.moveTo(end - 7.dp.toPx(), to - 4.dp.toPx())
                    path.lineTo(end - 2.dp.toPx(), to)
                    path.lineTo(end - 7.dp.toPx(), to + 4.dp.toPx())
                }
                drawPath(path, if (active) colors.primary else colors.outline,
                    style = Stroke(if (active) 2.dp.toPx() else 1.25.dp.toPx()))
            }
        }) {
            for (node in graph.nodes) key(node.job.id) {
                val job = node.job
                val active = current == job.id
                Column(Modifier.offset(node.x.dp, node.y.dp).size(nodeWidth.dp, nodeHeight.dp)
                    .background(if (active) colors.secondaryContainer else colors.surfaceContainer, shape)
                    .border(1.dp, if (active) colors.primary else colors.outlineVariant, shape)
                    .semantics { selected = active; contentDescription = "${t("vibe.graph")} · ${job.label}" }
                    .clickable(role = Role.Button) { choose(job.id) }.padding(horizontal = 8.dp),
                    verticalArrangement = Arrangement.Center) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        AgentLogo(job.profile.str("agent"), 14.dp)
                        VLabel(job.spec.id, Modifier.widthIn(max = 52.dp).padding(horizontal = 6.dp))
                        VStatus(job.status)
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
                            VStatus(job.status)
                        }
                        Text(job.label, fontSize = 14.sp, lineHeight = 19.sp, fontWeight = FontWeight.SemiBold)
                        if (active) Text(job.summary(next[job.round to job.spec.id].orEmpty()), fontSize = 13.sp,
                            lineHeight = 18.sp, color = if (active) colors.onSurface else colors.onSurfaceVariant)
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
                                VAction(t("vibe.choose")) { pickTaskModel() }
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
                    if (tabs.wide) { docks.explorer=Changes;docks.hideExplorer=false;docks.maximized=null } else go(Changes)
                }
            }
        }
    }
}
