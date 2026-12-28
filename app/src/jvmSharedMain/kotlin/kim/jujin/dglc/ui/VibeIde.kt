package kim.jujin.dglc.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.key.*
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kim.jujin.dglc.*
import kim.jujin.dglc.core.*
import kim.jujin.dglc.ui.VibeScreen.*

@Composable internal fun VibeMemory.Ide(model: AppModel, manual: () -> Unit, settings: () -> Unit, edit: (HostProfile?) -> Unit) {
    val local by model.local.collectAsState()
    val focus = LocalFocusManager.current
    val keyboard = WindowInsets.ime.getBottom(LocalDensity.current) > 0
    val conversation = remember(this, model) {
        movableContentOf {
            Conversation(local.preferences.vibeEnterSends, local.preferences.vibeYolo == true, model::setVibeYolo) { enabled ->
                runCatching {
                    model.modify { it.copy(preferences = it.preferences.copy(vibeEnterSends = enabled)) }
                }.onFailure { warning = tr("app.settings_save_failed", it.message.orEmpty()) }
            }
        }
    }
    val editor = remember(this) { movableContentOf { Editor() } }
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val width = maxWidth
        val height = maxHeight
        val windowHeight = with(LocalDensity.current) { LocalWindowInfo.current.containerSize.height.toDp() }
        val layout = docks.layout(width.value.toInt(), height.value.toInt(), screen, tabs.workspace.groups.size > 1,
            keyboard, windowHeight.value.toInt(), terminalInput = !workingFocus)
        val wide = layout.wide
        val compact = height < 420.dp
        val switching = !onHome && loadingPage
        val projectMode = !switching && !onHome && project != null && openingLog == null
        val shell = layout.bottom == Terminal && projectMode && screen !in listOf(Terminal,Logs)
        SideEffect { tabs.resize(wide,this@Ide); dockedTerminal = shell }
        val left = if (projectMode) layout.left else layout.left?.let { Projects }
        val right = layout.right.takeIf { projectMode }
        val grouped = wide && screen !in listOf(Terminal,HomeLogs,Logs)
        val shown = readableChats(layout.center, right, projectMode)
        SideEffect { chatsOnScreen = shown }
        DisposableEffect(this@Ide) { onDispose { chatsOnScreen = emptySet() } }
        val s = overview
        val needFiles = (left == Files || screen == Files && projectMode) && scope !in trees && s.connected && !s.busy && popup == null && prompt == null
        var attempted by remember(scope,left,screen) { mutableStateOf(false) }
        LaunchedEffect(scope,needFiles) {
            if (needFiles && !attempted) {
                attempted = true
                submit(command("file","name" to "."))
            }
        }
        fun previous() {
            focus.clearFocus()
            if (search) { search=false;query="" } else back()
        }
        Column(Modifier.fillMaxSize().onPreviewKeyEvent {
            if (it.type == KeyEventType.KeyDown && it.key == Key.Escape && popup == null && prompt == null &&
                reference == null && !terminalVisible && (!onHome || search || docks.maximized != null)) {
                previous()
                true
            } else false
        }) {
            if (!(compact && projectMode && keyboard)) {
                Row(Modifier.fillMaxWidth().height(VibeTarget).background(MaterialTheme.colorScheme.surfaceContainer),
                    verticalAlignment = Alignment.CenterVertically) {
                    if (wide) {
                        VIcon(UiIcons.terminal,t("vibe.manual"),click=manual)
                        Text("DGL",fontWeight=FontWeight.Bold,fontSize=15.sp)
                    } else if (onHome && screen != HomeLogs) VIcon(UiIcons.projects,t("vibe.projects")) { go(Projects) }
                    else VIcon(UiIcons.arrowLeft,t("vibe.previous"),click=::previous)
                    Box(Modifier.widthIn(max=if (wide) 208.dp else width * 0.32f)) { ProjectPicker(model) }
                    if (wide) {
                        val branch = s.git.str("branch")
                        if (projectMode && branch.isNotEmpty()) {
                            Icon(UiIcons.changes,null,Modifier.size(20.dp))
                            VLabel(branch,Modifier.widthIn(max=144.dp).padding(horizontal=8.dp))
                        }
                        VIcon(UiIcons.arrowLeft,t("vibe.previous")) { focus.clearFocus(); previousPage() }
                        VIcon(UiIcons.arrowRight,t("vibe.forward")) { focus.clearFocus();next() }
                    } else {
                        val title = when (screen) {
                            Home -> t("vibe.home")
                            HomeLogs -> t("vibe.home_logs")
                            Code -> current?.base?.file ?: t("vibe.code")
                            Diff,Changes -> t("vibe.diff")
                            Tasks -> t("vibe.tasks")
                            Terminal -> t("vibe.shell")
                            Files -> t("vibe.files")
                            Logs -> t("vibe.logs")
                            else -> chat?.name ?: t("vibe.new")
                        }
                        VLabel(openingLog?.source ?: title.orEmpty(),Modifier.weight(1f))
                    }
                    if (wide) Spacer(Modifier.weight(1f))
                    VIcon(UiIcons.search,t("vibe.search"),search) { search=!search;query="" }
                    if (wide) VIcon(UiIcons.settings,t("common.settings"),click=settings)
                }
                HorizontalDivider()
            }
            if (search) OutlinedTextField(query,{ query=it },Modifier.fillMaxWidth(),singleLine=true,
                placeholder={ Text(t("vibe.search")) })
            val chatReceipt = projectMode && (screen == Chat || right == Chat) &&
                s.progress?.phase in listOf("vibe.sending", "vibe.stopping")
            if ((s.busy && !chatReceipt) || openingLog != null) LinearProgressIndicator(Modifier.fillMaxWidth())
            if (openingLog != null) return@Column
            val selectionHint = when {
                !switching -> null
                !s.connected || !s.installed -> t("vibe.connect")
                selectionRejected -> t("vibe.stale")
                else -> null
            }
            val error = when {
                warning.isNotEmpty() && warning != selectionHint -> warning
                onHome || s.error == t("vibe.offline") || s.error == selectionHint -> ""
                else -> s.error
            }
            if (projectMode && !s.connected) VAction(t("vibe.offline"),true) { go(Projects) }
            if (error.isNotEmpty()) Text(error,Modifier.padding(horizontal=VibeInset),fontSize=13.sp,color=MaterialTheme.colorScheme.error)
            val page: @Composable ColumnScope.() -> Unit = {
                if (switching) Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                    if (selectionHint == null) Text(t("preview.loading"))
                    else Column(Modifier.verticalScroll(rememberScrollState()).padding(horizontal = VibeInset),
                        horizontalAlignment = Alignment.CenterHorizontally) {
                        Text(selectionHint, textAlign = TextAlign.Center)
                        VAction(t("vibe.projects"), style = VActionStyle.Primary) { go(Projects) }
                    }
                } else when (screen) {
                    Home -> {
                        Column(Modifier.weight(1f)) { Overview(model,edit,left == Projects) }
                        if (!wide) VAction(t("vibe.home_logs"), modifier=Modifier.fillMaxWidth()) { go(HomeLogs) }
                    }
                    HomeLogs, Logs -> LogView()
                    Chat -> if (projectMode) conversation() else ProjectList(model,edit)
                    Tasks -> if (projectMode) TaskList() else Overview(model,edit,left == Projects)
                    Files -> FilesView()
                    Code -> if (current != null) editor() else conversation()
                    Changes -> ChangeList()
                    Diff -> DiffView()
                    Terminal -> TerminalPane(model,local.preferences)
                    Projects, Settings, Models, Approval, Usage, Team -> Unit
                }
            }
            if (layout.center || left!=null || right!=null) Row(Modifier.weight(1f).fillMaxWidth()
                .onFocusChanged { workingFocus = it.hasFocus }.focusGroup()) {
                if (wide) Rail(layout,true)
                if (left != null) {
                    Column(if (!layout.center) Modifier.weight(1f) else
                        Modifier.width(minOf(docks.leftWidth.dp,width*0.28f))) {
                        ToolHeader(Dock.Left,left)
                        when (left) {
                            Files -> FilesView()
                            Changes -> ChangeList()
                            else -> ProjectList(model,edit)
                        }
                    }
                    if (layout.center) Boundary(Dock.Left,width,height)
                }
                if (layout.center) Column(Modifier.weight(1f)) {
                    if (grouped) VibeGroups(this@Ide,page) else page()
                }
                if (right != null) {
                    if (layout.center) Boundary(Dock.Right,width,height)
                    Column(if (!layout.center) Modifier.weight(1f) else
                        Modifier.width(minOf(docks.rightWidth.dp,width*0.39f))) {
                        ToolHeader(Dock.Right,right)
                        when (right) {
                            Chat -> conversation()
                            Usage -> UsagePanel(host)
                            else -> TaskList()
                        }
                    }
                }
                if (wide) Rail(layout,false)
            }
            if (wide && grouped && (!keyboard || shell) && (layout.center || layout.bottom != null)) {
                if (layout.bottom != null && layout.center) Boundary(Dock.Bottom,width,height)
                BottomTools(layout)
                if (layout.bottom != null) {
                    Column(if (!layout.center) Modifier.weight(1f) else
                        Modifier.height(minOf(docks.bottomHeight.dp,height*0.48f))) {
                        if (shell) TerminalPane(model,local.preferences) else LogView(docked=true)
                    }
                }
            } else if (layout.phoneNav && !switching) {
                HorizontalDivider()
                Navigation(width,compact,manual)
            }
        }
        Popups(model,settings,edit,width,height,wide)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable private fun VibeMemory.Popups(model: AppModel,settings: () -> Unit,edit: (HostProfile?) -> Unit,
                                          width: Dp,height: Dp,wide: Boolean) {
    val panel = if (modelsOverSettings) Settings else popup ?: return
    val narrow = width < 680.dp
    val categoryList = panel == Settings && narrow && category != null && !modelsOverSettings && setupImport == null
    val dismiss = { if (categoryList) category = null else dismissPopup() }
    val size = Modifier.fillMaxWidth().heightIn(max=height*0.8f)
    @Composable fun team() {
        val local by model.local.collectAsState()
        Column(Modifier.verticalScroll(rememberScrollState()).padding(VibeInset)) {
            TeamChoices(false, local.preferences.vibeYolo == true)
        }
    }
    if (panel == Approval || !wide && (panel == Models || panel == Projects || panel == Usage || panel == Team)) {
        ModalBottomSheet(onDismissRequest = ::dismissPopup,
            sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = panel == Models || panel == Team)) {
            Column(if (panel == Models) Modifier.fillMaxWidth().height(height * 0.8f) else size) {
                when (panel) {
                    Models -> ModelPicker()
                    Usage -> {
                        Row(Modifier.fillMaxWidth().padding(start = VibeInset), verticalAlignment = Alignment.CenterVertically) {
                            Text(t("vibe.usage"), Modifier.weight(1f), fontWeight = FontWeight.SemiBold)
                            VIcon(UiIcons.refresh, t("vibe.refresh")) { refreshUsage(usageHost ?: host) }
                        }
                        UsagePanel(usageHost ?: host)
                    }
                    Approval -> LazyColumn { items(overview.approvals,key={it.id}) { ApprovalRequest(it) } }
                    Team -> {
                        Text(t("vibe.orchestrate"), Modifier.padding(horizontal = VibeInset), fontWeight = FontWeight.SemiBold)
                        team()
                    }
                    else -> ProjectList(model,edit)
                }
            }
        }
        return
    }
    Dialog(dismiss,properties=DialogProperties(usePlatformDefaultWidth=false)) {
        val frame = if (panel == Settings || panel == Models) {
            Modifier.widthIn(max = if (panel == Settings) 920.dp else 680.dp)
                .fillMaxWidth().height((height - 24.dp).coerceIn(0.dp, 680.dp))
        } else Modifier.widthIn(max = 516.dp).then(size)
        Surface(Modifier.padding(horizontal = 12.dp).then(frame)) {
            Column {
                Row(Modifier.fillMaxWidth().height(VibeTarget).padding(start=VibeInset),
                    verticalAlignment=Alignment.CenterVertically) {
                    if (categoryList || modelsOverSettings || setupImport?.saving == false) VIcon(UiIcons.arrowLeft,t("common.back"),click=dismiss)
                    Text(t(when {
                        modelsOverSettings || panel == Models -> "vibe.choose"
                        setupImport != null -> "vibe.import_project"
                        panel == Settings -> "vibe.setup"
                        panel == Usage -> "vibe.usage"
                        panel == Team -> "vibe.orchestrate"
                        else -> "vibe.manage_projects"
                    }),
                        Modifier.weight(1f),fontWeight=FontWeight.SemiBold,maxLines=1,overflow=TextOverflow.Ellipsis)
                    if (panel == Usage) VIcon(UiIcons.refresh,t("vibe.refresh")) { refreshUsage(usageHost ?: host) }
                    VIcon(UiIcons.close,t("common.close"),click=::closePopup)
                }
                HorizontalDivider()
                when (panel) {
                    Settings -> {
                        val local by model.local.collectAsState()
                        AgentSettings(settings, narrow, local.preferences.vibeYolo == true, model::setVibeYolo)
                    }
                    Models -> ModelPicker()
                    Usage -> UsagePanel(usageHost ?: host)
                    Team -> team()
                    else -> ProjectList(model,edit)
                }
            }
        }
    }
}
