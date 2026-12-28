package kim.jujin.dglc

import kim.jujin.dglc.core.*

interface AgentInbox {
    fun tick(sources: List<Pair<String, AgentSnapshot>>, visible: Set<String>, settings: AgentNotificationSettings): AgentInboxResult
    /** Reads the open Vibe questions of a host before [tick]. True while its connection is still needed for them. */
    fun followVibe(client: ClientConnection, settings: AgentNotificationSettings): Boolean = false
    fun markRead(id: String)
    fun close() {}
}
object NoAgentInbox : AgentInbox {
    override fun tick(sources: List<Pair<String, AgentSnapshot>>, visible: Set<String>, settings: AgentNotificationSettings) = AgentInboxResult()
    override fun markRead(id: String) {}
}
val ClientConnection.agentEndpoint: String get() = "${host.username}@${host.endpoint}"

/** Host and project of a Vibe question. The name of a chat starts as its first message, so a notification leaves it out. */
fun AgentNotice.chatPlace(hosts: List<HostProfile>): String? = chat?.let {
    val host = hosts.firstOrNull { h -> h.id == endpoint }?.alias ?: endpoint
    "${displayTreeText(host)} · ${displayTreeText(it.projectName)}"
}

fun AgentNotice.notificationTitle(connections: List<ClientConnection>, hosts: List<HostProfile> = emptyList()): String {
    chatPlace(hosts)?.let { return "${agentName(event.agent)} · $it" }
    val source = connections.asSequence()
        .filter { it.agentEndpoint == endpoint && it.observedAgents.server == event.server }
        .maxByOrNull { it.sessionListing?.value?.revision ?: 0L }
    val host = displayTreeText(source?.host?.alias ?: endpoint)
    val session = source?.remote?.value?.sessionName(event.session) ?: displayTreeText(event.session)
    val suffix = if (event.actor == "parent") "" else t("agent.subagent_suffix")
    return "${agentName(event.agent)} · $host · $session · ${event.pane}$suffix"
}
