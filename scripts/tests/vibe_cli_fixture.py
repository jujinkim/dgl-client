"""A stdio-only provider for runner and Android handoff tests. Never loads credentials."""
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys

exe = Path(sys.argv[0]).name
home = Path.home()
args = sys.argv[1:]
scenario = (home / 'scenario').read_text() if (home / 'scenario').exists() else ''
session = exe + '-fixture'
scope = dict(threadId=session, turnId='turn')
acp = exe in ('agy', 'grok')


def send(**data):
    if acp:
        data.update(jsonrpc='2.0')
    print(json.dumps(data), flush=True)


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
if exe == 'claude':
    requested = args[args.index('--permission-mode') + 1]
    mode = {'manual': 'ask', 'auto': 'auto', 'bypassPermissions': 'yolo'}[requested]
    if '--tools' in args:
        assert mode == 'ask'
        mode = 'read'
    assert args[args.index('--permission-prompts') + 1] == 'host'
    # Claude 2.1.358 denies approvals and drops AskUserQuestion unless a prompt tool is named.
    assert args[args.index('--permission-prompt-tool') + 1] == 'stdio'
    if '--resume' in args:
        assert args[args.index('--resume') + 1] == session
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


def finish():
    if exe == 'claude':
        send(type='result', subtype='success', result='implemented, checked', session_id=session)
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
        finish()


def write():
    log('writes', exe)
    Path('new.txt').write_text('from worker\n')
    if scenario == 'commit':
        for command in (['add', 'new.txt'], ['commit', '-qm', 'from agent']):
            subprocess.run(['git', '-c', 'user.name=fixture', '-c', 'user.email=test@example.org', *command], check=True)


def prompt(query):
    log('prompts', exe)
    log('modes', exe + ' ' + mode)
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
        if '"phase":"plan"' in query:
            text = json.dumps(dict(tasks=[dict(id='a', goal='write', role='implementation', access='write',
                                               paths=['new.txt'], depends=[], done='file added')]))
        elif '"phase":"review"' in query:
            assert 'implemented, checked' in query
            text = '{"complete":"reviewed"}'
        else:
            text = 'direct answer'
        repeat(method='item/agentMessage/delta', eventId='first', params=dict(scope, delta=text))
    else:
        chunk('ACP answer')
    if scenario == 'contract':
        question()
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
            assert m['request'] == dict(subtype='initialize', hooks={})
            start('--resume' in args)
            if mode == 'yolo' and no_bypass:
                requested = mode = 'plan'
            # A disabled auto mode is still reported here, as Claude 2.1.358 does.
            send(type='control_response', response=dict(subtype='success', request_id='init',
                 response=dict(current_permission_mode=requested, models=[dict(value='sonnet', supportedEffortLevels=['high'])])))
        elif m['type'] == 'user':
            assert '--model' in args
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
            assert params == dict(protocolVersion=1, clientInfo=dict(name='dgl', title='DGL', version='1'),
                                  clientCapabilities=dict(elicitation=dict(form={})))
            result = dict(protocolVersion=1, agentCapabilities=dict(loadSession=True))
        else:
            assert params['capabilities']['experimentalApi']
    elif method == 'initialized':
        continue
    elif method == 'account/read':
        result = dict(account=None if scenario == 'expired' else dict(type='chatgpt'))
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
    elif method in ('thread/start', 'thread/resume'):
        access = params['sandbox'], params['approvalPolicy'], params['approvalsReviewer']
        mode = {('read-only', 'on-request', 'user'): 'read', ('workspace-write', 'on-request', 'user'): 'ask',
                ('workspace-write', 'on-request', 'auto_review'): 'auto', ('danger-full-access', 'never', 'user'): 'yolo'}[access]
        if (mode == 'yolo' and no_bypass) or (mode == 'auto' and no_auto):
            send(id=ident, error=dict(code=-32600, message='redacted'))
            continue
        if method == 'thread/resume':
            assert params['threadId'] == session
        if not params.get('ephemeral'):
            assert params['model'] == 'gpt-test'
        start(method == 'thread/resume')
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
    elif method in ('session/new', 'session/load'):
        assert params['mcpServers'] == [] and params['cwd'] == str(Path.cwd())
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
                assert set(meta) == {'yoloMode', 'autoMode'} and meta['yoloMode'] is not meta['autoMode']
                mode = 'yolo' if meta['yoloMode'] else 'auto'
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
        mode = {'auto': 'auto', 'accept-edits': 'edits'}[params['modeId']]
    elif method in ('session/set_model', 'session/set_config_option'):
        assert params['sessionId'] == session
        if exe == 'agy':
            assert params['configId'] == 'model' and params['value'] == 'acp-test'
        else:
            assert params['modelId'] == 'acp-test'
        model_set = True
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
