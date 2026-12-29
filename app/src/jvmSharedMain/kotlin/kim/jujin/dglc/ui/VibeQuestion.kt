package kim.jujin.dglc.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kim.jujin.dglc.core.t
import kotlinx.serialization.json.*

internal data class QuestionKey(val host: String, val id: String, val revision: Long)

/** Share selections across chat and the request list, but never across tickets. */
@Composable internal fun VibeMemory.QuestionCard(a: VibeApproval, form: VibeQuestionForm, enabled: Boolean) {
    val colors = MaterialTheme.colorScheme
    val key = QuestionKey(host, a.id, a.revision)
    val selected = choices[key].orEmpty()
    val meta = buildList {
        if (form.total > 1) add("${form.index} / ${form.total}")
        if (form.header.isNotEmpty()) add(form.header)
        if (form.options.isNotEmpty()) add(t(if (form.multiple) "vibe.question_many" else "vibe.question_one"))
    }
    if (meta.isNotEmpty()) Text(meta.joinToString(" · "), color = colors.onSurfaceVariant, fontSize = 12.sp)
    SelectionContainer {
        Text(form.question, fontWeight = FontWeight.SemiBold, fontSize = 15.sp, lineHeight = 21.sp)
    }
    form.options.forEachIndexed { index, option ->
        val picked = index in selected
        val action = if (form.multiple) {
            Modifier.toggleable(picked, enabled, Role.Checkbox) { checked ->
                choices[key] = if (checked) selected + index else selected - index
            }
        } else {
            Modifier.selectable(picked, enabled, Role.RadioButton) { choices[key] = setOf(index) }
        }
        val shape = MaterialTheme.shapes.small
        Row(Modifier.fillMaxWidth().heightIn(min = VibeTarget)
            .background(if (picked) colors.secondaryContainer else colors.surface, shape)
            .border(1.dp, if (picked) colors.primary else colors.outlineVariant, shape)
            .then(action).padding(10.dp), verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            if (form.multiple) Checkbox(picked, onCheckedChange = null, enabled = enabled)
            else RadioButton(picked, onClick = null, enabled = enabled)
            Column(Modifier.weight(1f)) {
                Text(option.label, fontSize = 14.sp, lineHeight = 20.sp, fontWeight = FontWeight.Medium)
                if (option.recommended) VLabel(t("vibe.recommended"), accent = true)
                if (option.description.isNotEmpty()) Text(option.description, fontSize = 13.sp,
                    lineHeight = 18.sp, color = colors.onSurfaceVariant)
            }
        }
    }
    fun reply(answer: Any) = command("decide", "approval" to a.id, "revision" to a.revision, "answer" to answer)
    FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        VAction(t("vibe.decline"), enabled = enabled) { submit(reply(false)) }
        if (form.custom) {
            val label = if (form.options.isEmpty()) "vibe.answer" else "vibe.question_custom"
            VAction(t(label), form.options.isEmpty(), enabled = enabled) {
                confirm(label, reply(true), context = a.body, hint = t("vibe.answer"))
            }
        }
        if (form.options.isNotEmpty()) {
            VAction(t(if (form.index < form.total) "vibe.question_next" else "vibe.answer"),
                style = VActionStyle.Primary, enabled = enabled && selected.isNotEmpty()) {
                submit(reply(buildJsonObject { putJsonArray("selected") { selected.sorted().forEach { add(it) } } }))
            }
        }
    }
}
