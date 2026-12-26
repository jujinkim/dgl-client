"""A stdio-only deterministic provider for test_vibe.py. Never loads credentials."""
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys


def send(**data):
    print(json.dumps(data), flush=True)


exe = Path(sys.argv[0]).name
home = Path.home()
if '--version' in sys.argv:
    print('2.1.350' if exe == 'claude' else '0.180.0')
    sys.exit()
if 'auth' in sys.argv:
    send(loggedIn=True)
    sys.exit()
assert not {'--always-approve', '--dangerously-skip-permissions', '--yolo', '--worktree'} & set(sys.argv)
settings = {'codex': '.codex/hooks.json', 'claude': '.claude/settings.json',
            'grok': '.grok/hooks/dgl-observer-v1.json', 'agy': '.gemini/config/hooks.json'}
data = json.loads((home / settings[exe]).read_text())
hook = (data['dgl-observer-v1']['SessionStart'][0] if exe == 'agy'
        else data['hooks']['SessionStart'][0]['hooks'][0])['command']


def start():
    if not (home / 'disabled').exists():
        subprocess.run(shlex.split(hook), input=b'{"hook_event_name":"SessionStart"}', check=True,
                       stdout=subprocess.DEVNULL)


def prompt():
    with (home / 'prompts').open('a') as output:
        output.write(exe + '\n')


for line in sys.stdin:
    m = json.loads(line)
    method = m.get('method')
    ident = m.get('id')
    params = m.get('params', {})
    if exe == 'claude':
        if m['type'] == 'control_request':
            start()
            send(type='control_response', response=dict(request_id='init', response=dict(models=[dict(value='sonnet')])))
        if m['type'] == 'user':
            prompt()
            send(type='system', session_id='claude-fixture')
            send(type='stream_event', event=dict(delta=dict(text='working')))
            send(type='control_request', request_id='approval', request=dict(subtype='can_use_tool', tool_name='Write',
                 input=dict(file_path='new.txt')))
        if m['type'] == 'control_response':
            if m['response']['response']['behavior'] == 'allow':
                Path('new.txt').write_text('from worker\n')
            send(type='result', subtype='success', result='implemented, checked', session_id='claude-fixture')
        continue
    result = {}
    if method == 'initialize':
        result = dict(protocolVersion=1, agentCapabilities=dict(loadSession=True))
    elif method == 'initialized':
        continue
    elif method == 'account/read':
        result = dict(account=dict(type='chatgpt'))
    elif method == 'hooks/list':
        result = dict(data=[dict(hooks=[dict(eventName='sessionStart', enabled=True, command=hook,
            trustStatus='untrusted' if (home / 'untrusted').exists() else 'trusted')])])
    elif method == 'model/list':
        result = dict(data=[dict(model='gpt-test', supportedReasoningEfforts=[dict(reasoningEffort='high')])])
    elif method in ('thread/start', 'thread/resume'):
        start()
        result = dict(thread=dict(id='codex-fixture'))
    elif method == 'turn/start':
        prompt()
        query = params['input'][0]['text']
        send(id=ident, result={})
        if '"phase":"plan"' in query:
            text = json.dumps(dict(tasks=[dict(id='a', goal='write', role='implementation', access='write',
                                               paths=['new.txt'], depends=[], done='file added')]))
        elif '"phase":"review"' in query:
            assert 'implemented, checked' in query
            text = '{"complete":"reviewed"}'
        else:
            text = 'direct answer'
        send(method='item/agentMessage/delta', params=dict(delta=text))
        send(method='turn/completed', params=dict(turn=dict(status='completed')))
        continue
    elif method in ('session/new', 'session/load'):
        start()
        result = dict(sessionId='acp-fixture', configOptions=[
            dict(id='model', category='model', options=[dict(value='acp-test')])])
    elif method == 'session/prompt':
        prompt()
        send(method='session/update', params=dict(update=dict(sessionUpdate='agent_message_chunk',
                                                            content=dict(text='ACP answer'))))
        result = dict(stopReason='end_turn')
    send(id=ident, result=result)
