"""A stdio-only provider for runner and Android handoff tests. Never loads credentials."""
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import time

exe = Path(sys.argv[0]).name
home = Path.home()
args = sys.argv[1:]
scenario = (home / 'scenario').read_text() if (home / 'scenario').exists() else ''
if ':' in scenario:  # 'claude:expired grok:exit' concerns only the CLIs it names.
    scenario = dict(item.split(':') for item in scenario.split()).get(exe, '')
session = exe + '-fixture'
scope = dict(threadId=session, turnId='turn')
acp = exe in ('agy', 'grok')
copied = False  # Whether this process works in a copy of the session.
final = 'implemented, checked'


def send(**data):
    if acp:
        data.update(jsonrpc='2.0')
    print(json.dumps(data), flush=True)


def limited():
    path = home / 'limited'
    return path.exists() and exe in path.read_text().split()


def used():
    """Percent of the weekly allowance spent by this CLI's account."""
    path = home / 'used'
    return json.loads(path.read_text()).get(exe, 25) if path.exists() else 25


RESET = int(time.time()) + 7200


def quota():
    window = dict(usedPercent=used(), windowDurationMins=10080, resetsAt=RESET)
    return dict(limitId='codex', primary=window, secondary=None)


def claude_quota(request_id):
    reset = time.strftime('%Y-%m-%dT%H:%M:%S+00:00', time.gmtime(RESET))
    limits = [dict(kind='session', group='session', percent=4, resets_at=reset, scope=None),
              dict(kind='weekly_all', group='weekly', percent=used(), percent_precise=used() + .5, resets_at=reset, scope=None)]
    send(type='control_response', response=dict(subtype='success', request_id=request_id,
         response=dict(rate_limits_available=True, rate_limits=dict(limits=limits))))


def log(name, value):
    with (home / name).open('a') as output:
        output.write(value + '\n')


if '--version' in args:
    print('dgl-fixture', '2.1.350' if exe == 'claude' else '0.180.0')
    sys.exit()
if 'auth' in args:
    assert exe == 'claude' and args == ['auth', 'status', '--json']
    send(loggedIn=scenario != 'expired')
    sys.exit()
assert '--worktree' not in args and '--yolo' not in args
# What the organization or account behind this CLI refuses.
no_bypass, no_auto = scenario in ('no-bypass', 'limited'), scenario in ('no-auto', 'limited')
mode = 'ask'
assert not {'TMUX', 'TMUX_PANE', 'CLAUDECODE'} & os.environ.keys()
assert os.environ['DISABLE_AUTOUPDATER'] == '1'
if exe == 'claude' and '--permission-mode' not in args:
    # An idle quota read: no hooks, tools, servers, saved session or prompt.
    assert args[args.index('--tools') + 1] == '' and '--no-session-persistence' in args
    assert '--strict-mcp-config' in args and json.loads(args[args.index('--settings') + 1]) == dict(disableAllHooks=True)
    for line in sys.stdin:
        m = json.loads(line)
        if m['request']['subtype'] == 'initialize':
            send(type='control_response', response=dict(subtype='success', request_id=m['request_id'], response={}))
        else:
            assert m['request'] == dict(subtype='get_usage', skip_behaviors=True)
            log('readings', exe)
            claude_quota(m['request_id'])
    sys.exit()
if exe == 'claude':
    requested = args[args.index('--permission-mode') + 1]
    mode = {'manual': 'ask', 'auto': 'auto', 'bypassPermissions': 'yolo'}[requested]
    if '--tools' in args:
        assert mode == 'ask'
        mode = 'read'
    assert args[args.index('--permission-prompts') + 1] == 'host'
    # Claude 2.1.358 denies approvals and drops AskUserQuestion unless a prompt tool is named.
    assert args[args.index('--permission-prompt-tool') + 1] == 'stdio'
    assert '--replay-user-messages' in args
    if '--resume' in args:
        assert args[args.index('--resume') + 1] == session
    if '--fork-session' in args:
        assert mode == 'read' and '--resume' in args and '--no-session-persistence' in args
        copied, session = True, 'claude-copy'
    if '--model' in args:
        assert args[args.index('--model') + 1] == 'sonnet'
elif exe == 'codex':
    assert args[0] == 'app-server' and 'multi_agent' in args
elif exe == 'agy':
    assert args in (['acp', '--sandbox'], ['acp', '--dangerously-skip-permissions'])
    if '--sandbox' not in args:
        mode = 'yolo'
else:
    assert args in (['--no-auto-update', 'agent', 'stdio'], ['--no-auto-update', 'agent', '--always-approve', 'stdio'])

settings = {'codex': '.codex/hooks.json', 'claude': '.claude/settings.json',
            'grok': '.grok/hooks/dgl-observer-v1.json', 'agy': '.gemini/config/hooks.json'}
data = json.loads((home / settings[exe]).read_text())
hook = (data['dgl-observer-v1']['SessionStart'][0] if exe == 'agy'
        else data['hooks']['SessionStart'][0]['hooks'][0])['command']


def start(resume):
    log('sessions', exe + (' resume' if resume else ' new'))
    if exe in ('claude', 'grok') and scenario != 'disabled':
        session_start()


def session_start(event='SessionStart'):
    log('starts', exe)
    command = data['dgl-observer-v1'][event][0]['command'] if exe == 'agy' else hook
    payload = dict(hookEventName=event) if exe == 'agy' else dict(hook_event_name=event)
    subprocess.run(shlex.split(command), input=json.dumps(payload).encode(), check=True,
                   stdout=subprocess.DEVNULL)


def repeat(**message):
    send(**message)
    if scenario == 'contract':
        send(**message)


def spend():
    """100 tokens in, 60 of them cached, and 7 out per turn, as each CLI reports them."""
    if exe == 'claude':
        start = dict(input_tokens=30, cache_read_input_tokens=60, cache_creation_input_tokens=10, output_tokens=1)
        send(type='stream_event', event=dict(type='message_start', message=dict(id='message', usage=start)))
        send(type='stream_event', event=dict(type='message_delta', delta={}, usage=dict(output_tokens=7)))
    elif exe == 'codex':
        last = dict(inputTokens=100, cachedInputTokens=60, outputTokens=7)
        total = {key: value + 5000 for key, value in last.items()}
        send(method='thread/tokenUsage/updated', params=dict(scope, tokenUsage=dict(last=last, total=total)))
        send(method='account/rateLimits/updated', params=dict(rateLimits=quota()))
    elif exe == 'agy':
        usage = dict(inputTokens=40, cachedReadTokens=60, outputTokens=5, thoughtTokens=2, totalTokens=107)
        send(method='session/update', params=dict(sessionId=session, update=dict(
            sessionUpdate='usage_update', used=107, size=1000, _meta=dict(antigravity=dict(turnUsage=usage)))))
    else:
        folder = home / '.grok/sessions/project' / session
        folder.mkdir(parents=True, exist_ok=True)
        (folder / 'signals.json').write_text('{}')
        path = folder / 'usage.json'
        turns = json.loads(path.read_text())['turns'] if path.exists() else []
        turns.append(dict(inputTokens=100, cachedReadTokens=60, outputTokens=7))
        path.write_text(json.dumps(dict(turns=turns)))


def refuse():
    """The provider stops this turn at its limit, after some of the work is done."""
    if exe == 'claude':
        send(type='rate_limit_event', rate_limit_info=dict(status='rejected', resetsAt=RESET), session_id=session)
        send(type='assistant', error='rate_limit', message=dict(content=[]), session_id=session)
        send(type='result', subtype='success', is_error=True, api_error_status=429, session_id=session)
    elif exe == 'codex':
        send(method='turn/completed', params=dict(threadId=session, turn=dict(
            id='turn', status='failed', error=dict(codexErrorInfo='usageLimitExceeded'))))
    elif exe == 'agy':
        # An error this client does not know. Only the CLI's own report explains it.
        send(id=prompt_id, error=dict(code=-32603, message='redacted'))
    else:
        send(id=prompt_id, error=dict(code=-32603, message='redacted', data=dict(kind='rate_limited')))


def finish():
    if exe == 'claude':
        send(type='result', subtype='success', result=final, session_id=session)
    elif exe == 'codex':
        send(method='turn/completed', params=dict(threadId=session, turn=dict(id='turn', status='completed')))
    else:
        send(id=prompt_id, result=dict(stopReason='end_turn'))


def question():
    q = dict(question='Which file?')
    if exe == 'claude':
        repeat(type='control_request', request_id='question', request=dict(subtype='can_use_tool',
               tool_name='AskUserQuestion', tool_use_id='ask', input=dict(questions=[q])))
    elif exe == 'codex':
        repeat(id='question', method='item/tool/requestUserInput',
               params=dict(scope, itemId='ask', questions=[dict(q, id='file')]))
    else:
        schema = dict(type='object', properties=dict(file=dict(type='string')), required=['file'])
        repeat(id='question', method='elicitation/create',
               params=dict(sessionId=session, mode='form', message=q['question'], requestedSchema=schema))


def permission():
    if exe == 'claude':
        item = dict(type='tool_use', id='write', name='Write')
        repeat(type='assistant', message=dict(content=[item]))
        repeat(type='control_request', request_id='approval', request=dict(subtype='can_use_tool',
               tool_name='Write', tool_use_id='write', input=dict(file_path='new.txt')))
    elif exe == 'codex':
        item = dict(id='write', type='commandExecution', command='write new.txt')
        repeat(method='item/started', params=dict(scope, item=item))
        repeat(id='approval', method='item/commandExecution/requestApproval',
               params=dict(scope, itemId='write', command=item['command'], availableDecisions=['accept', 'decline']))
    else:
        item = dict(toolCallId='write', title='write new.txt', rawInput=dict(path='new.txt'))
        repeat(method='session/update', params=dict(sessionId=session, update=dict(item, sessionUpdate='tool_call')))
        options = [dict(kind='allow_always', optionId='always'), dict(kind='allow_once', optionId='once')]
        if scenario == 'ambiguous':
            options.append(dict(kind='allow_once', optionId='other'))
        repeat(id='approval', method='session/request_permission',
               params=dict(sessionId=session, options=options, toolCall=item))
    if scenario == 'exit-waiting':
        (home / 'waiting').write_text(str(os.getpid()))


def answer(key, result):
    log('answers', exe + ' ' + key)
    if key == 'question':
        if exe == 'claude':
            assert result['behavior'] == 'allow'
            assert result['updatedInput']['answers'] == {'Which file?': 'new.txt'}
        elif exe == 'codex':
            assert result == dict(answers=dict(file=dict(answers=['new.txt'])))
        else:
            assert result == dict(action='accept', content=dict(file='new.txt'))
        permission()
    else:
        assert key == 'approval'
        if exe == 'claude':
            allowed = result['behavior'] == 'allow'
            if allowed:
                assert result['updatedInput'] == dict(file_path='new.txt')
        elif exe == 'codex':
            allowed = result['decision'] == 'accept'
        else:
            allowed = result['outcome'] == dict(outcome='selected', optionId='once')
            assert allowed or result['outcome'] == dict(outcome='cancelled')
        if allowed:
            write()
        if scenario != 'unreported':
            end_tool(allowed)
        finish()


def end_tool(allowed):
    if exe == 'claude':
        result = dict(type='tool_result', tool_use_id='write', content='redacted', is_error=not allowed)
        repeat(type='user', message=dict(role='user', content=[result]), session_id=session)
    elif exe == 'codex':
        item = dict(id='write', type='commandExecution', command='write new.txt')
        repeat(method='item/completed', params=dict(scope, item=dict(item, status='completed' if allowed else 'declined')))
    else:
        for status in ('in_progress', 'completed' if allowed else 'failed'):
            repeat(method='session/update', params=dict(sessionId=session, update=dict(
                sessionUpdate='tool_call_update', toolCallId='write', status=status)))


def write():
    log('writes', exe)
    Path('new.txt').write_text('from worker\n')
    if scenario == 'commit':
        for command in (['add', 'new.txt'], ['commit', '-qm', 'from agent']):
            subprocess.run(['git', '-c', 'user.name=fixture', '-c', 'user.email=test@example.org', *command], check=True)


def say(text):
    global final
    final = text
    if exe == 'claude':
        send(type='system', session_id=session)
        send(type='stream_event', event=dict(delta=dict(text=text)))
    elif exe == 'codex':
        send(method='item/agentMessage/delta', params=dict(scope, delta=text))
        send(method='item/completed', params=dict(scope, item=dict(type='agentMessage', phase='final_answer', text=text)))
    else:
        chunk(text)


def hold():
    """Work until the test lets this CLI go on."""
    end = time.time() + 20
    while not (home / 'go').exists() and time.time() < end:
        time.sleep(.05)


def added(text):
    """A message during the turn, as Codex 0.180 and Claude 2.1.358 take it."""
    log('added', exe + ' ' + text.replace('\n', ' '))
    if scenario == 'late':
        # The turn is over. Claude starts another one by itself, and Codex turns the message away.
        finish()
        if exe == 'codex':
            return False
    if exe == 'claude':
        send(type='user', uuid=m['uuid'], isReplay=True, message=m['message'], session_id=session)
    else:
        send(id=ident, result=dict(turnId='turn'))
    say('heard ' + text.split('\n')[-1])
    finish()
    return True


def prompt(query):
    if 'The user asks this beside the work' in query:
        log('asides', exe + ' ' + ('copy' if copied else 'text') + ' ' + mode)
        (home / (exe + '-aside')).write_text(query)
        say('beside the work')
        spend()
        return refuse() if limited() else finish()
    log('prompts', exe)
    log('modes', exe + ' ' + mode)
    (home / (exe + '-prompt')).write_text(query)
    if query.startswith('Plan first'):
        if scenario == 'permission':
            say('the plan')
            return permission()
        say('the plan')
        return finish()
    if scenario in ('steer', 'late') and 'more words' not in query:
        if acp:
            chunk('working')
            hold()
            return finish()
        return say('working')
    if scenario == 'damaged':
        print('{"id":"once","id":"twice"}', flush=True)
        return
    if scenario == 'exit':
        sys.exit(2)
    if scenario == 'expired-turn':
        if exe == 'claude':
            send(type='assistant', error='authentication_failed', session_id=session)
        elif exe == 'codex':
            send(method='turn/completed', params=dict(threadId=session, turn=dict(
                id='turn', status='failed', error=dict(codexErrorInfo='unauthorized'))))
        else:
            send(id=prompt_id, error=dict(code=-32000, message='redacted'))
        return
    if exe == 'claude':
        send(type='system', session_id=session)
        repeat(type='stream_event', uuid='first', event=dict(delta=dict(text='working')))
    elif exe == 'codex':
        if scenario == 'discuss' and '"phase":"plan"' in query:
            text = json.dumps(dict(discuss=dict(topic='Tabs or panes?', roles=['ux', 'core'])))
        elif scenario == 'discuss' and '"phase":"review"' in query:
            text = '{"direct":true}'
        elif scenario == 'discuss':
            text = 'panes' if 'You take part in a discussion' in query else 'decided'
        elif '"phase":"plan"' in query:
            text = json.dumps(dict(tasks=[dict(id='a', goal='write', role='implementation', access='write',
                                               paths=['new.txt'], depends=[], done='file added')]))
        elif '"phase":"review"' in query:
            assert 'implemented, checked' in query or 'direct answer' in query
            text = '{"complete":"reviewed"}'
        else:
            text = 'direct answer'
        repeat(method='item/agentMessage/delta', eventId='first', params=dict(scope, delta=text))
    else:
        chunk('ACP answer')
    spend()
    if limited():
        refuse()
    elif scenario == 'contract':
        question()
    elif scenario == 'discuss':
        finish()
    elif mode == 'yolo':
        write()
        finish()
    elif exe == 'claude' or scenario in ('ambiguous', 'exit-waiting', 'permission'):
        permission()
    else:
        finish()


def chunk(text):
    repeat(method='session/update', eventId='chunk-' + text, params=dict(sessionId=session,
           update=dict(sessionUpdate='agent_message_chunk', content=dict(type='text', text=text))))


model_set = False
for line in sys.stdin:
    m = json.loads(line)
    method = m.get('method')
    ident = m.get('id')
    params = m.get('params', {})
    if exe == 'claude':
        if m['type'] == 'control_request':
            if m['request']['subtype'] == 'set_permission_mode':
                target = m['request']['mode']
                if target == 'auto' and no_auto:
                    reply = dict(subtype='error', error='redacted')
                else:
                    mode = {'auto': 'auto', 'default': 'ask'}[target]
                    reply = dict(subtype='success', response=dict(mode=target))
                send(type='control_response', response=dict(reply, request_id=m['request_id']))
                continue
            if m['request']['subtype'] == 'get_usage':
                claude_quota(m['request_id'])
                continue
            assert m['request'] == dict(subtype='initialize', hooks={})
            start('--resume' in args)
            if mode == 'yolo' and no_bypass:
                requested = mode = 'plan'
            # A disabled auto mode is still reported here, as Claude 2.1.358 does.
            send(type='control_response', response=dict(subtype='success', request_id='init',
                 response=dict(current_permission_mode=requested, models=[dict(value='sonnet', supportedEffortLevels=['high'])])))
        elif m['type'] == 'user':
            assert '--model' in args
            if 'uuid' in m:
                added(m['message']['content'])
            else:
                prompt(m['message']['content'])
        else:
            assert m['type'] == 'control_response' and m['response']['subtype'] == 'success'
            answer(m['response']['request_id'], m['response']['response'])
        continue
    if acp:
        assert m['jsonrpc'] == '2.0'
    result = {}
    if 'result' in m:
        answer(ident, m['result'])
        continue
    if method == 'initialize':
        if acp:
            assert params in [dict(protocolVersion=1, clientInfo=dict(name='dgl', title='DGL', version='1'),
                                   clientCapabilities=capabilities) for capabilities in (dict(elicitation=dict(form={})), {})]
            idle = not params['clientCapabilities']
            result = dict(protocolVersion=1, agentCapabilities=dict(loadSession=True))
        else:
            assert params['capabilities']['experimentalApi']
    elif method == 'initialized':
        continue
    elif method == 'account/read':
        result = dict(account=None if scenario == 'expired' else dict(type='chatgpt'))
    elif method == 'account/rateLimits/read':
        log('readings', exe)
        result = dict(rateLimitsByLimitId=dict(codex=quota()))
    elif method == '_x.ai/billing':
        log('readings', exe)
        result = dict(config=dict(creditUsagePercent=used(), currentPeriod=dict(start=RESET - 7 * 86400, end=RESET)))
    elif method == 'hooks/list':
        assert params['cwds'] == [str(Path.cwd())]
        hooks = [dict(eventName=event[0].lower() + event[1:], handlerType='command',
                      enabled=True, command=handler['command'], trustStatus='trusted')
                 for event, groups in data['hooks'].items() for group in groups for handler in group['hooks']]
        if scenario in ('untrusted', 'modified'):
            hooks[-1]['trustStatus'] = scenario
        elif scenario == 'disabled':
            hooks[0]['enabled'] = False
        elif scenario == 'missing-route':
            hooks = [h for h in hooks if h['eventName'] != 'preToolUse']
        elif scenario == 'wrong-agent':
            hooks[0]['command'] = hook.replace('--agent Codex', '--agent Claude')
        hooks.append(dict(eventName='sessionStart', handlerType='command', command='other',
                          enabled=False, trustStatus='untrusted'))
        result = dict(data=[dict(cwd=str(Path.cwd()), hooks=hooks)])
    elif method == 'model/list':
        if not params.get('cursor'):
            result = dict(data=[dict(model='hidden', hidden=True)], nextCursor='next')
        else:
            assert params['cursor'] == 'next'
            result = dict(data=[dict(model='gpt-test', supportedReasoningEfforts=[dict(reasoningEffort='high')])])
    elif method in ('thread/start', 'thread/resume', 'thread/fork'):
        access = params['sandbox'], params['approvalPolicy'], params['approvalsReviewer']
        mode = {('read-only', 'on-request', 'user'): 'read', ('workspace-write', 'on-request', 'user'): 'ask',
                ('workspace-write', 'on-request', 'auto_review'): 'auto', ('danger-full-access', 'never', 'user'): 'yolo'}[access]
        if (mode == 'yolo' and no_bypass) or (mode == 'auto' and no_auto):
            send(id=ident, error=dict(code=-32600, message='redacted'))
            continue
        if method != 'thread/start':
            assert params['threadId'] == session
        if method == 'thread/fork':
            assert mode == 'read' and params['ephemeral'] and params['excludeTurns'] and params['model'] == 'gpt-test'
            if scenario == 'no-copy':
                send(id=ident, error=dict(code=-32600, message='redacted'))
                continue
            copied, session = True, 'codex-copy'
            scope['threadId'] = session
        if not params.get('ephemeral'):
            assert params['model'] == 'gpt-test'
        start(method != 'thread/start')
        if scenario == 'constrained':
            mode, access = 'ask', ('workspace-write', 'on-request', 'user')
        kinds = {'read-only': 'readOnly', 'workspace-write': 'workspaceWrite', 'danger-full-access': 'dangerFullAccess'}
        result = dict(thread=dict(id=session), sandbox=dict(type=kinds[access[0]]),
                      approvalPolicy=access[1], approvalsReviewer=access[2])
    elif method == 'turn/start':
        assert params['threadId'] == session and params['effort'] == 'high'
        send(id=ident, result=dict(turn=dict(id='turn')))
        # Codex 0.180 queues SessionStart on thread/start and thread/resume.
        # It runs on the first turn, before the first model request.
        send(method='turn/started', params=dict(threadId=session, turn=dict(id='turn')))
        if scenario != 'silent-start':
            session_start()
        prompt(params['input'][0]['text'])
        continue
    elif method == 'turn/steer':
        assert params['threadId'] == session and params['expectedTurnId'] == 'turn'
        if not added(params['input'][0]['text']):
            send(id=ident, error=dict(code=-32600, message='no active turn to steer'))
        continue
    elif method in ('session/new', 'session/load'):
        assert params['mcpServers'] == [] and params['cwd'] == str(Path.cwd())
        if exe == 'agy' and method == 'session/new' and (idle or model_set):
            # A session for the CLI's own /usage command. It runs no hook and no model.
            send(id=ident, result=dict(sessionId='quota'))
            send(method='session/update', params=dict(sessionId='quota', update=dict(
                sessionUpdate='available_commands_update', availableCommands=[dict(name='usage')])))
            continue
        if scenario == 'expired':
            send(id=ident, error=dict(code=-32000, message='redacted'))
            continue
        if method == 'session/load':
            assert params['sessionId'] == session
            if scenario == 'resume-error':
                send(id=ident, error=dict(code=-32001, message='redacted'))
                continue
            chunk('prior history')
        resumed = method == 'session/load'
        start(resumed)
        if method == 'session/new':
            result['sessionId'] = session
        if exe == 'grok':
            meta = params.get('_meta')
            if meta:
                # Without an explicit yoloMode, Grok follows the host's own default mode.
                assert set(meta) == {'yoloMode', 'autoMode'} and not (meta['yoloMode'] and meta['autoMode'])
                mode = 'yolo' if meta['yoloMode'] else 'auto' if meta['autoMode'] else 'ask'
            else:
                mode = 'ask'
            assert ('--always-approve' in args) == (mode == 'yolo')
        if exe == 'agy' and scenario != 'limited':
            offered = ['default', 'accept-edits', *([] if no_auto else ['auto']), 'plan']
            result['modes'] = dict(currentModeId='default', availableModes=[dict(id=x, name=x) for x in offered])
        if exe == 'agy':
            result['configOptions'] = [dict(id='model', category='model', options=[dict(options=[dict(value='acp-test')])])]
        else:
            result['models'] = dict(availableModels=[dict(modelId='acp-test')])
    elif method == 'session/set_mode':
        assert exe == 'agy' and '--sandbox' in args and params['sessionId'] == session
        if scenario == 'auto-refused' and params['modeId'] == 'auto':
            send(id=ident, error=dict(code=-32602, message='redacted'))
            continue
        mode = {'auto': 'auto', 'accept-edits': 'edits', 'plan': 'plan'}[params['modeId']]
    elif method in ('session/set_model', 'session/set_config_option'):
        assert params['sessionId'] == session
        if exe == 'agy':
            assert params['configId'] == 'model' and params['value'] == 'acp-test'
        else:
            assert params['modelId'] == 'acp-test'
        model_set = True
    elif method == 'session/prompt' and params['sessionId'] == 'quota':
        assert params['prompt'] == [dict(type='text', text='/usage')]
        log('readings', exe)
        reset = time.strftime('%Y-%m-%d %H:%M KST', time.localtime(RESET))
        text = f"""### Quota
- **Gemini Models**
  - Weekly Limit Remaining: 100%
  - Five Hour Limit Remaining: 100%
- **ACP models**
  - Weekly Limit Remaining: {100 - used()}% (resets {reset})
  - Five Hour Limit Remaining: 90%
"""
        send(method='session/update', params=dict(sessionId='quota', update=dict(
            sessionUpdate='agent_message_chunk', content=dict(type='text', text=text))))
        result = dict(stopReason='end_turn')
    elif method == 'session/prompt':
        assert model_set and params['sessionId'] == session
        prompt_id = ident
        if exe == 'agy':
            send(method='session/update', params=dict(sessionId=session,
                 update=dict(sessionUpdate='available_commands_update', availableCommands=[])))
            # AGY 1.6 runs SessionStart only for a new conversation.
            if scenario != 'silent-start':
                session_start('PreInvocation' if resumed else 'SessionStart')
        prompt(params['prompt'][0]['text'])
        continue
    else:
        raise AssertionError(method)
    send(id=ident, result=result)
