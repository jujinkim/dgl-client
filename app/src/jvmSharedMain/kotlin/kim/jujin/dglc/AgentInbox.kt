package kim.jujin.dglc

import kim.jujin.dglc.core.*

interface AgentInbox {
    fun tick(sources: List<Pair<String, AgentSnapshot>>, visible: Set<String>, settings: AgentNotificationSettings): AgentInboxResult
    fun markRead(id: String)
    fun close() {}
}
object NoAgentInbox : AgentInbox {
    override fun tick(sources: List<Pair<String, AgentSnapshot>>, visible: Set<String>, settings: AgentNotificationSettings) = AgentInboxResult()
    override fun markRead(id: String) {}
}
val ClientConnection.agentEndpoint: String get() = "${host.username}@${host.endpoint}"

fun AgentNotice.notificationTitle(connections: List<ClientConnection>): String {
    val source = connections.asSequence()
        .filter { it.agentEndpoint == endpoint && it.observedAgents.server == event.server }
        .maxByOrNull { it.sessionListing?.value?.revision ?: 0L }
    val host = displayTreeText(source?.host?.alias ?: endpoint)
    val session = source?.remote?.value?.sessionName(event.session) ?: displayTreeText(event.session)
    val suffix = if (event.actor == "parent") "" else t("agent.subagent_suffix")
    return "${agentName(event.agent)} · $host · $session · ${event.pane}$suffix"
}
