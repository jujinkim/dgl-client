"""Headless provider protocols. No CLI prompt, account or token goes in argv or stderr."""
import json
import os
from pathlib import Path
import queue
import re
import shutil
import signal
import subprocess
import threading
import time

import observer
from store import ROOT, Problem, encode, require, uid

AGENTS = tuple(observer.EVENTS)
MODEL = re.compile(r'[\w][\w./:+@-]{0,159}')


def installation(agent):
    exe = shutil.which(agent.lower())
    if not exe:
        return ''
    target = Path(exe).resolve()
    if agent == 'Claude' and target.parent == Path.home() / '.local/share/claude/versions':
        return 'native'
    if agent == 'Agy' and target == Path.home() / '.local/bin/agy' and not Path(exe).is_symlink():
        # Only the self-updating CLI supports this command. Never run a shell installer.
        try:
            help_text = subprocess.run([exe, 'update', '--help'], stdin=subprocess.DEVNULL,
                                       stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=5)
            if help_text.returncode == 0 and b'Usage of update:' in help_text.stdout:
                return 'native'
        except (OSError, subprocess.SubprocessError):
            pass
    if agent == 'Codex' and str(target).startswith(str(observer.codex_home() / 'packages/standalone') + os.sep):
        return 'native'
    if agent == 'Grok' and 'Caskroom/grok-build/' in str(target) and shutil.which('brew'):
        return 'brew'
    if agent == 'Codex' and str(target).endswith('/node_modules/@openai/codex/bin/codex.js') and shutil.which('npm'):
        return 'npm'
    return ''


def update(agent):
    kind = installation(agent)
    commands = {('Claude', 'native'): ['claude', 'update'], ('Codex', 'native'): ['codex', 'update'],
                ('Agy', 'native'): ['agy', 'update'],
                ('Grok', 'brew'): ['brew', 'upgrade', '--cask', 'grok-build'],
                ('Codex', 'npm'): ['npm', 'install', '-g', '@openai/codex@latest']}
    require((agent, kind) in commands, 'installer')
    require(not any(agent in (p['agent'], p['daemon']) for p in observer.processes().values()), 'busy')
    subprocess.run(commands[agent, kind], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                   stderr=subprocess.DEVNULL, check=True, timeout=100, cwd=Path.home())


def config(agent, mux):
    require(agent in AGENTS)
    version, why = observer.cli_version(agent)
    require(version and not why, 'missing')
    require(agent not in observer.MINIMUM or observer.release_supported(agent, version), 'old')
    adapter = observer.ADAPTERS[agent]
    _, data = adapter.load(observer.config_paths()[agent])
    require(observer.HELPER.is_file() and not observer.HELPER.is_symlink() and
            observer.HELPER.read_text(encoding='utf8') == Path(observer.__file__).read_text(encoding='utf8'), 'hook')
    require(not data.get('disableAllHooks') and data.get('enabled', True) is not False and
            data.get('dgl-observer-v1', {}).get('enabled', True) is not False, 'inactive')
    # Verify every required route, not merely one DGL handler.
    expected = observer.transformed(data, agent, mux, True, observer.hook_events(agent, version))
    require(data == expected, 'hook')
    return version


def matching(profile, models):
    key = profile['model']
    require(key in models and (not profile.get('effort') or profile['effort'] in models[key]), 'model')


def discovery(agent, cwd, mux):
    require(agent in AGENTS)
    detail = dict(agent=agent, version='', models={}, error='', installer=installation(agent),
                  installed=False, active=False, login=False)
    try:
        info = observer.inspect(mux)
        c = next(c for c in info['configs'] if c['agent'] == agent)
        detail.update(version=c['version'][:100], installed=c['installed'], token=info['token'],
                      path=c['path'])
        config(agent, mux)
        with Protocol(agent, cwd) as client:
            models = client.start()
            detail.update(models=models, active=True, login=True)
    except Problem as exc:
        detail.update(error=str(exc))
    except Exception:
        detail.update(error='protocol')
    return detail


class Protocol:
    """One fresh authenticated session per job. SessionStart must precede user input."""
    def __init__(self, agent, cwd, profile=None, session='', readonly=False, tick=lambda: None):
        self.agent = agent
        self.cwd = str(cwd)
        self.profile = profile or {}
        self.session = session
        self.readonly = readonly
        self.tick = tick
        self.messages = queue.Queue(128)
        self.deadline = time.monotonic() + 25
        self.serial = 0
        self.proof = ROOT / 'probes' / uid()
        self.proc = None
        self.events = None
        self.answer = None
        self.text = ''
        self.done = False

    def __enter__(self):
        exe = shutil.which(self.agent.lower())
        require(exe, 'missing')
        if self.agent == 'Codex':
            args = ['app-server', '--disable', 'multi_agent', '-c', 'features.multi_agent_v2=false']
        elif self.agent == 'Claude':
            args = ['-p', '--verbose', '--input-format', 'stream-json', '--output-format', 'stream-json',
                    '--include-partial-messages', '--permission-mode', 'manual', '--permission-prompts', 'host',
                    '--disallowedTools', 'Agent,Task,TeamCreate,EnterWorktree']
            if self.readonly:
                args += ['--strict-mcp-config', '--tools', 'Read,Grep,Glob']
            if self.session:
                args += ['--resume', self.session]
            if self.profile:
                args += ['--model', self.profile['model']]
                if self.profile.get('effort'):
                    args += ['--effort', self.profile['effort']]
        elif self.agent == 'Agy':
            args = ['acp', '--sandbox']
        else:
            args = ['--no-auto-update', 'agent', 'stdio']
        self.proof.parent.mkdir(mode=0o700, exist_ok=True)
        require(not self.proof.parent.is_symlink(), 'storage')
        with self.proof.open('x') as f:
            f.write(self.agent)
        env = dict(os.environ, DGL_VIBE_CHALLENGE=self.proof.name, DISABLE_AUTOUPDATER='1')
        for key in ('TMUX', 'TMUX_PANE', 'CLAUDECODE'):
            env.pop(key, None)
        try:
            self.proc = subprocess.Popen([exe, *args], cwd=self.cwd, env=env, stdin=subprocess.PIPE,
                                         stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                         start_new_session=os.name != 'nt')
        except OSError:
            self.proof.unlink(missing_ok=True)
            raise
        threading.Thread(target=self.read, daemon=True).start()
        return self

    def read(self):
        try:
            while True:
                line = self.proc.stdout.readline(4 * 1024 * 1024)
                if not line or not line.endswith(b'\n'):
                    break
                self.messages.put(json.loads(line))
        except (ValueError, OSError):
            pass
        finally:
            self.messages.put(None)

    def __exit__(self, *exc):
        self.proof.unlink(missing_ok=True)
        if self.proc.poll() is None:
            try:
                if os.name == 'nt':
                    subprocess.run(['taskkill', '/PID', str(self.proc.pid), '/T', '/F'],
                                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=5)
                else:
                    os.killpg(self.proc.pid, signal.SIGTERM)
                self.proc.wait(timeout=2)
            except (OSError, subprocess.SubprocessError):
                if self.proc.poll() is None:
                    if os.name != 'nt':
                        os.killpg(self.proc.pid, signal.SIGKILL)
                    self.proc.kill()
                    self.proc.wait()
        self.proc.stdin.close()
        self.proc.stdout.close()

    def send(self, **message):
        if self.agent in ('Agy', 'Grok'):
            message.update(jsonrpc='2.0')
        self.proc.stdin.write((encode(message) + '\n').encode())
        self.proc.stdin.flush()

    def receive(self):
        while True:
            self.tick()
            require(not self.deadline or time.monotonic() < self.deadline, 'timeout')
            try:
                message = self.messages.get(timeout=.2)
                require(isinstance(message, dict), 'protocol')
                return message
            except queue.Empty:
                continue

    def rpc(self, method, **params):
        self.serial += 1
        self.send(id=self.serial, method=method, params=params)
        while True:
            m = self.receive()
            if m.get('id') == self.serial and 'method' not in m:
                require('result' in m, 'login' if method in ('account/read', 'session/new') else 'protocol')
                return m['result']
            self.handle(m)

    def start(self):
        if self.agent == 'Claude':
            models = self.claude_start()
        elif self.agent == 'Codex':
            models = self.codex_start()
        else:
            models = self.acp_start()
        end = time.monotonic() + 5
        while self.proof.read_text() != self.agent + ':active':
            require(time.monotonic() < end, 'inactive')
            self.tick()
            time.sleep(.05)
        self.proof.unlink()
        models = {k: [e for e in v if isinstance(e, str) and MODEL.fullmatch(e)]
                  for k, v in models.items() if isinstance(k, str) and MODEL.fullmatch(k)}
        require(models, 'model')
        if self.profile:
            matching(self.profile, models)
        return models

    def codex_start(self):
        self.rpc('initialize', clientInfo=dict(name='dgl', title='DGL', version='1'),
                 capabilities=dict(experimentalApi=True))
        self.send(method='initialized')
        require(self.rpc('account/read', refreshToken=False).get('account'), 'login')
        entries = self.rpc('hooks/list', cwds=[self.cwd])['data']
        hooks = [h for item in entries for h in item['hooks'] if observer.owned(
            {'type': 'command', 'command': h.get('command', '')})]
        require(any(h['eventName'] == 'sessionStart' for h in hooks) and
                all(h['enabled'] and h['trustStatus'] in ('trusted', 'managed') for h in hooks), 'inactive')
        models, cursor = {}, None
        for _ in range(32):
            page = self.rpc('model/list', **({'cursor': cursor} if cursor else {}))
            models.update({x['model']: [e['reasoningEffort'] for e in x['supportedReasoningEfforts']]
                           for x in page['data'] if not x.get('hidden')})
            cursor = page.get('nextCursor')
            if not cursor:
                break
        options = dict(cwd=self.cwd, sandbox='read-only' if self.readonly else 'workspace-write',
                       approvalPolicy='on-request')
        if self.profile:
            matching(self.profile, models)
            options.update(model=self.profile['model'])
        if self.session:
            thread = self.rpc('thread/resume', threadId=self.session, **options)
        else:
            thread = self.rpc('thread/start', ephemeral=not self.profile, **options)
        self.session = thread['thread']['id']
        return models

    def claude_start(self):
        auth = subprocess.run([shutil.which('claude'), 'auth', 'status', '--json'], stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, cwd=self.cwd, timeout=8)
        require(auth.returncode == 0 and json.loads(auth.stdout).get('loggedIn'), 'login')
        self.send(type='control_request', request_id='init', request=dict(subtype='initialize', hooks={}))
        while True:
            m = self.receive()
            if m.get('type') == 'control_response' and m['response'].get('request_id') == 'init':
                data = m['response']['response']
                require(data.get('current_permission_mode', 'manual') in ('manual', 'default'), 'inactive')
                return {x['value']: x.get('supportedEffortLevels', []) for x in data['models']}
            self.handle(m)

    def acp_start(self):
        hello = self.rpc('initialize', protocolVersion=1, clientCapabilities={})
        require(hello.get('protocolVersion') == 1, 'protocol')
        caps = hello['agentCapabilities']
        require(caps.get('loadSession'), 'protocol')
        opts = dict(cwd=self.cwd, mcpServers=[])
        if self.session:
            data = self.rpc('session/load', sessionId=self.session, **opts)
        else:
            data = self.rpc('session/new', **opts)
            self.session = data['sessionId']
        config = next((x for x in data.get('configOptions', []) if x.get('category') == 'model'), None)
        if config:
            models = {v['value']: [] for x in config['options'] for v in x.get('options', [x])}
        else:
            models = {x['modelId']: [] for x in data.get('models', {}).get('availableModels', [])}
        if self.profile:
            matching(self.profile, models)
            if config:
                self.rpc('session/set_config_option', sessionId=self.session, configId=config['id'],
                         value=self.profile['model'])
            else:
                self.rpc('session/set_model', sessionId=self.session, modelId=self.profile['model'])
        return models

    def prompt(self, prompt, events, answer):
        self.events, self.answer, self.deadline = events, answer, None
        if self.agent == 'Claude':
            self.send(type='user', message=dict(role='user', content=prompt))
        elif self.agent == 'Codex':
            self.rpc('turn/start', threadId=self.session, input=[dict(type='text', text=prompt, text_elements=[])],
                     effort=self.profile.get('effort') or None)
        else:
            result = self.rpc('session/prompt', sessionId=self.session, prompt=[dict(type='text', text=prompt)])
            require(result.get('stopReason') == 'end_turn', 'provider')
            self.done = True
        while not self.done:
            self.handle(self.receive())
        require(self.text.strip() and self.session, 'provider')
        return self.text

    def delta(self, text):
        if self.events and text:
            self.text += text
            require(len(self.text) <= 131072, 'large')
            self.events('delta', text)

    def tool(self, name):
        if self.events and name:
            self.events('tool', str(name)[:512])

    def ask(self, kind, details):
        require(self.answer is not None, 'inactive')
        if self.readonly and kind == 'permission':
            return None
        return self.answer(kind, details)

    def handle(self, m):
        method, p = m.get('method'), m.get('params', {})
        if self.agent == 'Claude':
            self.claude_event(m)
        elif 'id' in m:
            if method == 'session/request_permission':
                option = next((o for o in p['options'] if o['kind'] == 'allow_once'), None)
                allow = option and self.ask('permission', p['toolCall'])
                outcome = dict(outcome='selected', optionId=option['optionId']) if allow else dict(outcome='cancelled')
                self.send(id=m['id'], result=dict(outcome=outcome))
            elif method in ('item/commandExecution/requestApproval', 'item/fileChange/requestApproval'):
                choice = 'accept' if self.ask('permission', p) else 'decline'
                self.send(id=m['id'], result=dict(decision=choice))
            elif method == 'item/permissions/requestApproval':
                permissions = p['permissions'] if self.ask('permission', p) else {}
                self.send(id=m['id'], result=dict(permissions=permissions, scope='turn'))
            elif method == 'item/tool/requestUserInput':
                answers = {q['id']: dict(answers=[self.ask('question', q) or '']) for q in p['questions']}
                self.send(id=m['id'], result=dict(answers=answers))
            else:
                self.send(id=m['id'], error=dict(code=-32601, message='Unsupported'))
        elif method == 'session/update':
            update = p['update']
            if update['sessionUpdate'] == 'agent_message_chunk':
                self.delta(update['content'].get('text'))
            elif update['sessionUpdate'] == 'tool_call':
                self.tool(update.get('title'))
        elif method == 'item/agentMessage/delta':
            self.delta(p['delta'])
        elif method == 'item/started':
            if p['item']['type'] not in ('agentMessage', 'userMessage', 'reasoning'):
                self.tool(p['item'].get('command', p['item']['type']))
        elif method == 'item/completed' and p['item']['type'] == 'agentMessage':
            if p['item'].get('phase') == 'final_answer' or not self.text:
                self.text = p['item']['text']
        elif method == 'turn/completed':
            require(p['turn']['status'] == 'completed', 'provider')
            self.done = True

    def claude_event(self, m):
        kind = m.get('type')
        if m.get('session_id'):
            self.session = m['session_id']
        if kind == 'control_request':
            req = m['request']
            allowed = False
            values = req.get('input', {})
            if req.get('subtype') == 'can_use_tool':
                tool = req['tool_name']
                if tool == 'AskUserQuestion':
                    replies = {q['question']: self.ask('question', q) for q in values['questions']}
                    allowed = all(replies.values())
                    values = dict(values, answers=replies)
                elif tool not in ('Agent', 'Task', 'TeamCreate', 'EnterWorktree'):
                    allowed = self.ask('permission', dict(tool=tool, input=values))
            result = dict(behavior='allow', updatedInput=values) if allowed else dict(behavior='deny', message='Declined')
            self.send(type='control_response', response=dict(subtype='success', request_id=m['request_id'], response=result))
        elif kind == 'stream_event':
            self.delta(m['event'].get('delta', {}).get('text'))
        elif kind == 'assistant':
            for item in m['message']['content']:
                if item.get('type') == 'tool_use':
                    self.tool(item['name'])
        elif kind == 'result':
            require(not m.get('is_error') and m.get('subtype') == 'success', 'provider')
            self.text = m.get('result') or self.text
            self.done = True
