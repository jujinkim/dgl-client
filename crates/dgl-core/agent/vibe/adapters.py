"""Headless provider protocols. No CLI prompt, account or token goes in argv or stderr."""
from abc import ABC, abstractmethod
import hashlib
import json
import os
from pathlib import Path
import queue
import re
import shutil
import signal
import sqlite3
import subprocess
import threading
import time
import uuid
from contextlib import closing

import observer
from store import ROOT, Problem, encode, require, uid

AGENTS = tuple(observer.EVENTS)
# Known DGL recorders with the same one-use challenge protocol. The setup
# dialog and the HUD change independently of the code invoked by CLI hooks.
# d6cea66 predates AGY's distinct session/load proof, so it cannot serve AGY.
COMPATIBLE_RECORDERS = {
    '1a0fe39225cfcd989555c858aae5515c7b023a2d5798bb0b84ebf240c1a57660': ('Codex', 'Claude', 'Grok'),
    '5bb85c0d337e5f164899d08f38b878774f81962d15e663158b8d6570696dcad4': AGENTS,  # c038de7
    'eda2d0de544eb50ce875e9de24e9ed4c80838d686ade3c5bdaf6d8f30efa31cd': AGENTS,  # 5a05039
}
MODEL = re.compile(r'[\w][\w./:+@-]{0,159}')
CODEX_REQUESTS = ('item/commandExecution/requestApproval', 'item/fileChange/requestApproval',
                  'item/permissions/requestApproval', 'item/tool/requestUserInput')
ACP_REQUESTS = ('session/request_permission', 'elicitation/create')
# The run's frozen permission mode in each CLI's own terms. Without a mode a
# client keeps asking: discovery, plan probes and read-only tasks never need more.
CLAUDE_MODES = {None: 'manual', 'auto': 'auto', 'yolo': 'bypassPermissions'}
CODEX_MODES = {
    'yolo': dict(sandbox='danger-full-access', approvalPolicy='never', approvalsReviewer='user'),
    'auto': dict(sandbox='workspace-write', approvalPolicy='on-request', approvalsReviewer='auto_review'),
    None: dict(sandbox='workspace-write', approvalPolicy='on-request', approvalsReviewer='user'),
}
# Always send both. An omitted yoloMode follows the host's own Grok default, even always-approve.
GROK_MODES = {'auto': dict(yoloMode=False, autoMode=True), 'yolo': dict(yoloMode=True, autoMode=False),
              'ask': dict(yoloMode=False, autoMode=False)}
# Seconds between quota reads on a connection that is already open for a task.
USAGE_INTERVAL = 120
# Only the provider's own refusal counts as a limit. A budget the user set for one
# session, an overloaded server and a lost connection do not.
CODEX_LIMITS = ('usageLimitExceeded', 'rateLimitExceeded', 'apiKeySpendLimitExceeded', 'projectSpendLimitExceeded',
                'organizationSpendLimitExceeded', 'gatewaySpendLimitExceeded')
# How Codex and ACP agents report the end of a tool.
TOOL_ENDS = dict(completed='done', failed='failed', declined='declined', interrupted='stopped')
CLAUDE_LIMITS = ('rate_limit', 'billing_error')
# Claude's tools that start agents of its own, and the ones that would leave the project folder or outlive a turn.
CLAUDE_AGENTS = ('Agent', 'Task', 'Workflow')
CLAUDE_NEVER = ('TeamCreate', 'EnterWorktree')
# Background work that belongs to the request. A dev server or a watcher may go on for as long as it likes.
CLAUDE_CREW = ('local_agent', 'local_workflow', 'remote_agent')
CLAUDE_ENDS = dict(completed='done', failed='failed', stopped='stopped')
# Codex does not wake the main agent when an agent ends after its answer.
CODEX_REST = ('All agents you started have ended. Read what they report, check what changed and give the final answer. '
              'Do not start new agents for it.')
# ACP has no code for it. Matched only against the error object of a refused prompt.
ACP_LIMIT = re.compile(r'RESOURCE_EXHAUSTED|QuotaExhausted|quota (?:limit )?(?:reached|exhausted|exceeded)|'
                       r'usage[ _]limit|rate[ _-]limit(?:ed|[ _]exceeded|[ _]reached)|rate_limited', re.I)


def nonempty(value):
    return isinstance(value, str) and bool(value.strip()) and '\0' not in value


def identifier(value):
    require(nonempty(value) and len(value) <= 256 and not value.startswith('-'), 'protocol')
    return value


def unique_object(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), 'protocol')
    return obj


def invalid_number(_):
    raise Problem('protocol')


def questions(items, key):
    require(isinstance(items, list) and 1 <= len(items) <= 16 and
            all(isinstance(q, dict) and nonempty(q.get(key)) and nonempty(q.get('question'))
                and not q.get('isSecret') for q in items) and
            len({q[key] for q in items}) == len(items), 'protocol')
    return items


def explicit_permissions(profile):
    """Only grant a concrete network or file scope visible in the request."""
    if not isinstance(profile, dict) or set(profile) - {'network', 'fileSystem'}:
        return False
    network, files = profile.get('network'), profile.get('fileSystem')
    if network is not None and not (isinstance(network, dict) and set(network) == {'enabled'}
                                    and network['enabled'] is True):
        return False
    if files is None:
        return network is not None
    # The app-server can serialize unused fields as null. Never accept glob
    # expansion or an unknown scope alongside a concrete path.
    if (not isinstance(files, dict) or set(files) - {'read', 'write', 'entries', 'globScanMaxDepth'}
            or files.get('globScanMaxDepth') is not None):
        return False
    paths = False
    for mode in ('read', 'write'):
        values = files.get(mode)
        if values is not None:
            if not isinstance(values, list) or not all(map(nonempty, values)):
                return False
            paths |= bool(values)
    entries = files.get('entries')
    if entries is None:
        return paths
    if not isinstance(entries, list):
        return False
    for entry in entries:
        if (not isinstance(entry, dict) or set(entry) != {'access', 'path'}
                or entry['access'] not in ('read', 'write')):
            return False
        path = entry['path']
        if (not isinstance(path, dict) or set(path) != {'type', 'path'}
                or path['type'] != 'path' or not nonempty(path['path'])):
            return False
    return paths or bool(entries)


def quota(window, used, resets=None, scope=''):
    used = observer.number(used, 0, 1000)
    if used is None:
        return None
    return dict(window=window, used=used, resetsAt=observer.epoch_seconds(resets), scope=observer.text(scope, 64) or '')


def span(seconds):
    """The two windows every client names, else a short length such as 30d."""
    if not observer.number(seconds, 60):
        return 'credits'
    # A reported period can miss its nominal length by the second it was computed in.
    for name, length in (('five_hour', 5 * 3600), ('seven_day', 7 * 86400)):
        if abs(seconds - length) < 60:
            return name
    for unit, length in (('d', 86400), ('h', 3600)):
        if seconds >= length:
            return str(round(seconds / length)) + unit
    return str(round(seconds / 60)) + 'm'


def codex_quota(buckets):
    """Which window is primary depends on the plan. Only its length says what it is."""
    found = []
    for bucket, data in buckets.items():
        for name in ('primary', 'secondary'):
            window = data.get(name) or {}
            found.append(quota(span((window.get('windowDurationMins') or 0) * 60), window.get('usedPercent'),
                               window.get('resetsAt'), '' if bucket == 'codex' else data.get('limitName') or bucket))
    return [item for item in found if item]


def claude_quota(data):
    found = []
    for item in (data.get('rate_limits') or {}).get('limits') or []:
        window = {'session': 'five_hour', 'weekly': 'seven_day'}.get(item.get('group'))
        scope = item.get('scope')
        if isinstance(scope, dict):
            scope = scope.get('model') or scope
            scope = (scope.get('display_name') or scope.get('id')) if isinstance(scope, dict) else scope
        if window:
            found.append(quota(window, item.get('percent_precise', item.get('percent')), item.get('resets_at'), scope))
    return [item for item in found if item]


def agy_quota(report):
    """The CLI's own /usage report. Each model family has its own allowance."""
    found, scope = [], ''
    for line in report.splitlines():
        family = re.fullmatch(r'\s*[-*] \*\*(.{1,64}?)\*\*\s*', line)
        limit = re.fullmatch(r'\s*[-*] (Five Hour|Weekly) Limit Remaining: ([0-9.]{1,8})%'
                             r'(?: \(resets (\d{4}-\d\d-\d\d \d\d:\d\d)[^)]*\))?\s*', line)
        if family:
            scope = family[1]
        elif limit:
            # Printed in the time zone of this host.
            resets = time.mktime(time.strptime(limit[3], '%Y-%m-%d %H:%M')) if limit[3] else None
            found.append(quota('five_hour' if limit[1] == 'Five Hour' else 'seven_day',
                               max(0.0, 100 - float(limit[2])), resets, scope))
    return [item for item in found if item]


def grok_quota(data):
    data = data.get('config') or {}
    period = data.get('currentPeriod') or {}
    start, end = observer.epoch_seconds(period.get('start')), observer.epoch_seconds(period.get('end'))
    return [item for item in [quota(span(end - start if start and end else None), data.get('creditUsagePercent'), end)]
            if item]


def exhausted(limits, model):
    """When the last spent allowance of this model resets: 0 if unknown, None if none is spent."""
    def covers(scope):
        # "Claude and GPT models" covers both families, "GPT-5.3 Spark" only that model.
        families = [set(re.findall(r'[a-z]+|[0-9]+', part)) - {'model', 'models'}
                    for part in re.split(r' and |,|/', scope.lower())]
        words = set(re.findall(r'[a-z]+|[0-9]+', model.lower()))
        return any(family <= words for family in families)
    return max((item['resetsAt'] or 0 for item in limits if item['used'] >= 100 and covers(item['scope'])), default=None)


def tokens(data, total, cached, output):
    values = [observer.count(data.get(key)) or 0 for key in (total, cached, output)]
    return dict(zip(('input', 'cached', 'output'), values))


def sample(agent):
    """Read one account's quota without a prompt. None means the CLI or the account has none to show."""
    exe = shutil.which(agent.lower())
    if not exe or observer.quarantined(exe):
        return None
    try:
        # Not a project: no instructions, MCP servers or settings of the user's work apply here.
        folder = ROOT / 'usage'
        folder.mkdir(mode=0o700, exist_ok=True)
        require(not folder.is_symlink(), 'storage')
        with Protocol(agent, folder, idle=True) as client:
            return client.read_quota() or None
    except Exception:
        return None


def installation(agent):
    exe = shutil.which(agent.lower())
    if not exe:
        return ''
    target = Path(exe).resolve()
    if agent == 'Claude':
        versions = Path.home() / '.local/share/claude/versions'
        if target.parent == versions:
            return 'native'
        if not target.is_relative_to(versions):
            return ''
        # Claude Code on macOS can link versions/<release> into a versioned
        # app bundle. A leftover bundle alone does not identify the installer.
        bundle = re.fullmatch(r'bundles/([0-9]+\.[0-9]+\.[0-9]+)@[\w.-]+/claude\.app/Contents/MacOS/claude',
                              target.relative_to(versions).as_posix())
        if bundle:
            link = versions / bundle[1]
            try:
                if link.is_symlink() and link.samefile(target):
                    return 'native'
            except OSError:
                pass
        return ''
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
    try:
        subprocess.run(commands[agent, kind], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL, check=True, timeout=100, cwd=Path.home())
    except (subprocess.SubprocessError, OSError):
        raise Problem('update_failed') from None


def recorder_agents():
    """Never import or run a helper to determine whether it is compatible."""
    try:
        path = observer.HELPER
        if path.is_symlink() or not path.is_file():
            return ()
        source = path.read_text(encoding='utf8')
        if source == Path(observer.__file__).read_text(encoding='utf8'):
            return AGENTS
        return COMPATIBLE_RECORDERS.get(hashlib.sha256(source.encode()).hexdigest(), ())
    except (OSError, UnicodeError):
        return ()


def current_checks(profiles):
    """Apply the same account-wide invalidation to model selection and job admission."""
    if not any('token' in p for p in profiles):
        return profiles
    revisions = {}
    if observer.DB.is_file():
        try:
            with closing(sqlite3.connect(observer.DB.as_uri() + '?mode=ro', uri=True, timeout=0.1)) as settings:
                revisions = observer.setup_revisions(settings)
        except sqlite3.Error:
            return [p for p in profiles if 'token' not in p]
    return [p for p in profiles if 'token' not in p or
            p.get('config', {}).get('revision') == revisions.get(p['agent'], '')]


def config(agent, mux, *, inspected=None):
    """Validate the installed files and return the routes Codex must also report live."""
    require(agent in AGENTS)
    # Discovery already queried this CLI. Jobs must still check it afresh before launch.
    version, why = observer.cli_version(agent) if inspected is None else (inspected['version'], inspected['unsupported'])
    require(version and not why, 'version_failed' if why == 'failed' else why or 'missing')
    require(agent not in observer.MINIMUM or observer.release_supported(agent, version), 'old')
    adapter = observer.ADAPTERS[agent]
    try:
        _, data = adapter.load(observer.config_paths()[agent])
    except observer.Problem as exc:
        raise Problem(exc.code) from None
    except (OSError, ValueError):
        raise Problem('config') from None
    require(any(observer.owned(h) for h in adapter.handlers(data)), 'hook')
    require(not data.get('disableAllHooks') and data.get('enabled', True) is not False and
            data.get('dgl-observer-v1', {}).get('enabled', True) is not False, 'hooks_disabled')
    # Verify every required route, not merely one DGL handler.
    events = observer.hook_events(agent, version)
    try:
        expected = observer.transformed(data, agent, mux, True, events)
    except ValueError:
        raise Problem('config') from None
    require(data == expected, 'repair')
    require(agent in recorder_agents(), 'helper')
    if agent == 'Codex':
        command = observer.hook_command(agent, mux)
        return {(event[0].lower() + event[1:], command) for event in events}


def matching(profile, models):
    key = profile['model']
    require(key in models and (not profile.get('effort') or profile['effort'] in models[key]), 'model')


def discovery(agent, cwd, mux, *, inspection=None, automatic=False):
    require(agent in AGENTS)
    detail = dict(agent=agent, version='', models={}, error='', installer='',
                  installed=False, active=False, login=False)
    failure = 'inspection'
    try:
        if automatic:
            executable = shutil.which(agent.lower())
            require(executable, 'missing')
            require(not observer.quarantined(executable), 'first_launch')
        detail['installer'] = installation(agent)
        info = observer.inspect(mux, agents=[agent]) if inspection is None else inspection
        c = next(c for c in info['configs'] if c['agent'] == agent)
        # Both entry points review the very same inspection. Do not invoke the
        # other providers or copy the contents of any configuration file.
        detail.update(version=c['version'][:100], installed=c['installed'], path=c['path'], config=c)
        require(not c.get('error'), c.get('error'))
        detail['token'] = info['token']
        routes = config(agent, mux, inspected=c)
        with Protocol(agent, cwd) as client:
            failure = 'protocol'
            models = client.start(routes)
            detail.update(models=models, active=True, login=True)
    except Problem as exc:
        detail.update(error=str(exc))
    except Exception:
        detail.update(error=failure)
    return detail


class Session(ABC):
    """One authenticated CLI process and one single-use hook challenge per job.

    What every agent shares. A subclass speaks one CLI's protocol and declares what callers may rely on.
    """
    agent = ''
    # Takes in another message while it works. The others only have a next turn.
    steerable = False
    # Can copy a session that is in use. The others get the chat as text.
    forkable = False
    # The CLI itself keeps a read-only task from writing. The others need the project to themselves.
    enforces_readonly = False
    # Every model family has its own allowance. The other accounts have one.
    quota_per_model = False
    # Can run agents of its own inside one task. This client neither counts them as tasks nor isolates them.
    parallel = False
    # Hooks that wait for the first prompt cannot be checked without one. The error if they did not run.
    late_hook = ''

    def __init__(self, cwd, profile=None, session='', readonly=False, tick=lambda: None, mode=None,
                 meter=None, idle=False, fork=False, native=False):
        self.cwd = str(cwd)
        self.profile = profile or {}
        self.session = session
        self.readonly = readonly
        # Continue in a copy that is not saved. The session itself may be working at this moment.
        self.fork = fork
        # Everyone else is kept from it. Tasks that each start more agents would multiply without a limit.
        self.native = native and self.parallel and not readonly and not fork
        # The CLI's own agents that work at this moment.
        self.crew = set()
        # A reviewer or a bypass could widen a read-only task, so it gets neither.
        self.mode = None if readonly else mode
        # What the CLI accepted: the requested mode, 'auto', 'edits' or 'limited'.
        self.effective = self.mode
        self.tick = tick
        self.messages = queue.Queue(128)
        self.deadline = time.monotonic() + 25
        self.hook_deadline = None
        self.proof = ROOT / 'probes' / uid()
        self.proc = None
        self.events = None
        self.answer = None
        self.text = ''
        self.answers = []
        self.done = False
        self.failure = None
        # What the user adds during the turn, and what the CLI has not confirmed yet.
        self.inbox = None
        self.outbox = {}
        self.seen = {}
        # Quota and token readings go to the meter. They never decide the outcome of a task.
        self.meter = meter
        self.idle = idle
        self.reading = set()
        self.next_reading = None
        self.spent = {}
        self.resets = 0
        if session:
            identifier(session)

    # What a subclass provides.

    @abstractmethod
    def arguments(self):
        """The command line of the CLI, without any prompt, account or token."""

    def environment(self):
        """What the CLI only takes from its environment."""
        return {}

    @abstractmethod
    def open(self, routes):
        """Sign in and open or resume the session. Returns the models with their efforts."""

    @abstractmethod
    def submit(self, prompt):
        """Hand over the prompt of the turn."""

    @abstractmethod
    def handle(self, m):
        """One message of the CLI that is no reply to a request of this client."""

    @abstractmethod
    def read_quota(self):
        """The whole purpose of an idle connection. It opens no session except for AGY's own command."""

    # Only a steerable agent needs these two.

    def steer(self, seq, text):
        raise NotImplementedError

    def receive_note(self, message):
        """Settle a note once the CLI has taken or refused it. False for any other message."""
        raise NotImplementedError

    # Only an agent that calls start_meter needs these three.

    def ask_quota(self, key):
        raise NotImplementedError

    def quota_reply(self, message):
        """The key of the request that this message may answer, and the data."""
        raise NotImplementedError

    def parse_quota(self, data):
        raise NotImplementedError

    def challenge(self):
        """What the hook of this very session replaces with its proof."""
        return self.agent

    def identity(self, message):
        """The provider's own ID of a message, if it has one."""
        if 'uuid' in message or 'eventId' in message:
            return 'event', message.get('uuid', message.get('eventId'))

    # What every agent shares.

    def __enter__(self):
        exe = shutil.which(self.agent.lower())
        require(exe, 'missing')
        args = self.arguments()
        self.proof.parent.mkdir(mode=0o700, exist_ok=True)
        require(not self.proof.parent.is_symlink(), 'storage')
        with self.proof.open('x') as f:
            f.write(self.challenge())
        env = dict(os.environ, DGL_VIBE_CHALLENGE=self.proof.name, DISABLE_AUTOUPDATER='1', **self.environment())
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
        failure = 'protocol'
        try:
            while True:
                line = self.proc.stdout.readline(4 * 1024 * 1024)
                if not line:
                    failure = 'interrupted'
                    break
                require(line.endswith(b'\n'), 'protocol')
                message = json.loads(line, object_pairs_hook=unique_object, parse_constant=invalid_number)
                require(isinstance(message, dict), 'protocol')
                self.messages.put(message)
        except (Problem, ValueError, OSError, RecursionError):
            pass
        finally:
            self.failure = failure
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
                        try:
                            os.killpg(self.proc.pid, signal.SIGKILL)
                        except OSError:
                            # macOS refuses a group that is just exiting. Keep the original failure.
                            pass
                    self.proc.kill()
                    self.proc.wait()
        self.proc.stdin.close()
        self.proc.stdout.close()

    def send(self, **message):
        try:
            self.proc.stdin.write((encode(message) + '\n').encode())
            self.proc.stdin.flush()
        except OSError:
            raise Problem('interrupted') from None

    def check_open(self):
        require(not self.failure, self.failure)
        require(self.proc.poll() is None, 'interrupted')

    def first(self, channel, key, message):
        """One effect per provider ID. Equal text alone is not an event ID."""
        require(type(key) is int or nonempty(key), 'protocol')
        token = channel, key
        digest = hashlib.sha256(json.dumps(message, sort_keys=True).encode()).digest()
        if token in self.seen:
            require(self.seen[token] == digest, 'protocol')
            return False
        require(len(self.seen) < 32768, 'large')
        self.seen[token] = digest
        return True

    def take(self):
        message = self.messages.get(timeout=.2)
        require(message is not None, self.failure or 'protocol')
        return message

    def receive(self):
        """The next message to act on. None once a finished turn has its last confirmation."""
        while True:
            self.tick()
            self.check_turn_hook()
            self.request_quota()
            self.forward()
            require(not self.deadline or time.monotonic() < self.deadline, 'timeout')
            try:
                message = self.take()
            except queue.Empty:
                continue
            if self.reading and self.receive_quota(message):
                continue
            if self.outbox and self.receive_note(message):
                if self.done and not self.outbox:
                    return None
                continue
            identity = self.identity(message)
            if identity and not self.first(*identity, message):
                continue
            return message

    def forward(self):
        """Hand over what the user added meanwhile. Never before the turn itself has proved its hooks."""
        if not self.inbox or not self.steerable or self.hook_deadline is not None:
            return
        note = self.inbox.take()
        if note:
            self.steer(*note)

    def start_meter(self):
        if self.meter:
            self.next_reading = time.monotonic()

    def request_quota(self):
        """Ask beside the running task. A CLI that never answers is not asked again."""
        if self.next_reading is None or self.reading or time.monotonic() < self.next_reading:
            return
        self.next_reading = time.monotonic() + USAGE_INTERVAL
        key = 'quota-' + uid()
        self.reading.add(key)
        self.ask_quota(key)

    def receive_quota(self, message):
        key, data = self.quota_reply(message)
        if not isinstance(key, str) or key not in self.reading or 'method' in message:
            return False
        self.reading.remove(key)
        try:
            limits = self.parse_quota(data)
        except (KeyError, TypeError, ValueError, AttributeError, OverflowError):
            limits = []
        if limits:
            self.meter('limits', limits)
        else:
            self.next_reading = None
        return True

    def count(self, spent):
        if spent != self.spent and any(spent.values()):
            self.spent = spent
            self.meter('tokens', spent)

    def consume_start(self):
        if self.proof.read_text() != self.agent + ':active':
            return False
        self.proof.unlink()
        return True

    def check_turn_hook(self, *, required=False):
        if self.hook_deadline is None:
            return
        if self.consume_start():
            self.hook_deadline = None
        else:
            require(not required and time.monotonic() < self.hook_deadline, self.late_hook)

    def start(self, routes):
        models = self.open(routes)
        # Discovery must never submit a turn just to trigger a late hook.
        if not self.late_hook:
            end = time.monotonic() + 5
            while not self.consume_start():
                self.check_open()
                require(time.monotonic() < end, 'startup_hook')
                self.tick()
                time.sleep(.05)
        models = {k: [e for e in v if isinstance(e, str) and MODEL.fullmatch(e)]
                  for k, v in models.items() if isinstance(k, str) and MODEL.fullmatch(k)}
        require(models, 'no_models')
        if self.profile:
            matching(self.profile, models)
        return models

    def prompt(self, prompt, events, answer, save_session, inbox=None):
        """The answer to the last message of this turn. All of them are in self.answers."""
        require(self.events is None, 'stale')
        self.events, self.answer, self.deadline = events, answer, None
        self.save_session = save_session
        if self.session:
            save_session(self.session)
        self.submit(prompt)
        self.inbox = inbox
        # An answer can be complete before the CLI has confirmed the last note.
        while not self.done or self.outbox:
            try:
                message = self.receive()
                if message is not None:
                    self.handle(message)
            except Problem as exc:
                # The answer is complete. Only a message that came too late was never confirmed.
                if str(exc) != 'timeout' or not (self.done or self.answers):
                    raise
                break
        require(nonempty(self.text) and self.session, 'provider')
        require(len(self.text) <= 131072, 'large')
        self.answers = self.answers or [self.text]
        return self.text

    def delta(self, text):
        require(isinstance(text, str), 'protocol')
        if text:
            self.text += text
            require(len(self.text) <= 131072, 'large')
            self.events('delta', text)

    def tool(self, key, name):
        if self.first('tool', identifier(key), name):
            require(nonempty(name), 'protocol')
            self.events('tool', name[:512], key)

    def end_tool(self, key, state):
        """Only the CLI's own report or a refused approval ends a tool. The first of them counts.
        Codex names a refusal itself, and may ask more than once for one command."""
        if nonempty(key) and ('tool', key) in self.seen and ('end', key) not in self.seen:
            self.first('end', key, state)
            self.events('end', state, key)

    def staff(self, key, working):
        """One of the CLI's own agents started or ended."""
        before = len(self.crew)
        (self.crew.add if working else self.crew.discard)(key)
        if len(self.crew) != before:
            self.events('crew', len(self.crew))

    def ask(self, kind, details):
        require(self.answer is not None, 'inactive')
        if self.readonly and kind == 'permission':
            return False
        value = self.answer(kind, details)
        if kind == 'permission':
            return value is True
        return value if nonempty(value) else None


class ClaudeSession(Session):
    """Claude Code's stream-json, with this client as the prompt host."""
    agent = 'Claude'
    steerable = True
    forkable = True
    enforces_readonly = True
    parallel = True

    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        # Tokens by model request, and the ID of the one being answered.
        self.usage = {}
        self.current = ''
        self.refused = False
        # Only for agents of its own. The tool call of each one, and those that go on after that call.
        self.calls = {}
        self.background = set()
        self.unnamed = set()
        self.state = ''
        self.speaking = False
        self.reported = False
        self.ledger = None

    def arguments(self):
        if self.idle:
            return ['-p', '--verbose', '--input-format', 'stream-json', '--output-format', 'stream-json',
                    '--no-session-persistence', '--strict-mcp-config', '--tools', '',
                    '--settings', '{"disableAllHooks":true}']
        args = ['-p', '--verbose', '--input-format', 'stream-json', '--output-format', 'stream-json',
                '--include-partial-messages', '--permission-mode', self.claude_mode(),
                # "stdio" makes this client the prompt host, as the Agent SDK does. Without it, print mode
                # denies whatever needs approval and removes AskUserQuestion.
                '--permission-prompts', 'host', '--permission-prompt-tool', 'stdio',
                # Repeats each message at the moment the model takes it in.
                '--replay-user-messages',
                '--disallowedTools', ','.join(self.denied())]
        if self.native:
            # Claude plans its own workflows then, at the effort of the profile.
            args += ['--settings', '{"ultracode":true}']
        if self.readonly:
            args += ['--strict-mcp-config', '--tools', 'Read,Grep,Glob']
        if self.session:
            args += ['--resume', self.session]
        if self.fork:
            args += ['--no-session-persistence', *(['--fork-session'] if self.session else [])]
        if self.profile:
            args += ['--model', self.profile['model']]
            if self.profile.get('effort'):
                args += ['--effort', self.profile['effort']]
        return args

    def denied(self):
        return CLAUDE_NEVER if self.native else CLAUDE_AGENTS + CLAUDE_NEVER

    def environment(self):
        # "idle" then means that no agent or workflow is left either. The default can be changed on the host.
        return (dict(CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS='1', CLAUDE_CODE_BG_TASKS_REPORT_RUNNING='1') if self.native
                else dict(CLAUDE_CODE_DISABLE_WORKFLOWS='1'))

    def claude_mode(self):
        # Claude exits instead of bypassing permissions as root.
        root = getattr(os, 'geteuid', lambda: 1)() == 0
        return CLAUDE_MODES['auto' if self.mode == 'yolo' and root else self.mode]

    def control(self, key, **request):
        self.send(type='control_request', request_id=key, request=request)
        while True:
            m = self.receive()
            if m.get('type') == 'control_response' and m['response'].get('request_id') == key:
                return m['response']
            self.handle(m)

    def open(self, routes):
        try:
            auth = subprocess.run([shutil.which('claude'), 'auth', 'status', '--json'], stdin=subprocess.DEVNULL,
                                  stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, cwd=self.cwd, timeout=8)
        except subprocess.TimeoutExpired:
            raise Problem('timeout') from None
        require(auth.returncode == 0 and json.loads(auth.stdout).get('loggedIn') is True, 'login')
        reply = self.control('init', subtype='initialize', hooks={})
        require(reply.get('subtype') == 'success', 'protocol')
        self.start_meter()
        if self.native and self.meter:
            # The totals of a resumed session go on, so only the difference belongs to this task.
            reading = self.control('ledger', subtype='get_usage', skip_behaviors=True)
            if reading.get('subtype') == 'success':
                self.ledger = self.model_tokens((reading['response'].get('session') or {}).get('model_usage'))
        data = reply['response']
        current = data.get('current_permission_mode', 'manual')
        if self.mode is None:
            require(current in ('manual', 'default'), 'permission_mode')
        elif self.mode == 'auto' or current != CLAUDE_MODES['yolo']:
            # A refused bypass lands in the user's default mode, even plan, and a
            # disabled auto mode is still reported as auto. Only this reply is proof.
            for mode, effective in (('auto', 'auto'), ('default', 'limited')):
                if self.control('mode-' + mode, subtype='set_permission_mode', mode=mode).get('subtype') == 'success':
                    self.effective = effective
                    break
            else:
                raise Problem('permission_mode')
        return {x['value']: x.get('supportedEffortLevels', []) for x in data['models']}

    def submit(self, prompt):
        self.state = ''
        self.send(type='user', message=dict(role='user', content=prompt))

    def steer(self, seq, text):
        key = str(uuid.uuid4())
        self.outbox[key] = seq
        self.send(type='user', uuid=key, message=dict(role='user', content=text))

    def receive_note(self, message):
        # A turn that is just ending leaves the message to the next one. Both have a result.
        if message.get('type') != 'user' or message.get('isReplay') is not True or message.get('uuid') not in self.outbox:
            return False
        self.inbox.settle(self.outbox.pop(message['uuid']), True)
        self.deadline = None
        return True

    def ask_quota(self, key):
        self.send(type='control_request', request_id=key, request=dict(subtype='get_usage', skip_behaviors=True))

    def quota_reply(self, message):
        reply = message.get('response') if message.get('type') == 'control_response' else message
        return (reply.get('request_id'), reply.get('response')) if isinstance(reply, dict) else (None, None)

    def parse_quota(self, data):
        return claude_quota(data)

    def read_quota(self):
        require(self.control('init', subtype='initialize', hooks={}).get('subtype') == 'success', 'protocol')
        return self.parse_quota(self.control('usage', subtype='get_usage', skip_behaviors=True)['response'])

    def count_tokens(self, event):
        """Each model request reports its input at the start and its output at the end."""
        message = event.get('message') if event.get('type') == 'message_start' else None
        if isinstance(message, dict):
            usage = message.get('usage') or {}
            values = [observer.count(usage.get(key)) or 0 for key in
                      ('cache_read_input_tokens', 'input_tokens', 'cache_creation_input_tokens')]
            self.usage[message.get('id')] = dict(input=sum(values), cached=values[0], output=0)
            self.current = message.get('id')
        elif event.get('type') == 'message_delta' and self.current in self.usage:
            self.usage[self.current]['output'] = observer.count((event.get('usage') or {}).get('output_tokens')) or 0
            spent = {key: sum(item[key] for item in self.usage.values()) for key in ('input', 'cached', 'output')}
            # The stream only has the main agent. A result may already have counted the others.
            self.count({key: max(value, self.spent.get(key, 0)) for key, value in spent.items()} if self.native else spent)

    @staticmethod
    def model_tokens(usage):
        """The running total of every model, its own agents included."""
        total = dict(input=0, cached=0, output=0)
        for item in usage.values() if isinstance(usage, dict) else ():
            values = [observer.count(item.get(key)) or 0 if isinstance(item, dict) else 0 for key in
                      ('inputTokens', 'cacheReadInputTokens', 'cacheCreationInputTokens', 'outputTokens')]
            total['input'] += sum(values[:3])
            total['cached'] += values[1]
            total['output'] += values[3]
        return total

    def check_limit(self, m):
        """A refused request can still be retried or covered by extra usage. Only a failed result is final."""
        kind = m['type']
        if kind == 'rate_limit_event':
            info = m.get('rate_limit_info') or {}
            self.refused = info.get('status') == 'rejected'
            self.resets = observer.epoch_seconds(info.get('resetsAt')) or 0 if self.refused else 0
        elif kind == 'assistant':
            self.refused = m.get('error') in CLAUDE_LIMITS
        elif kind == 'result' and m.get('is_error'):
            require(not self.refused and m.get('api_error_status') != 429, 'usage_limit')

    def handle(self, m):
        kind = m['type']
        if m.get('error') == 'authentication_failed':
            raise Problem('login')
        if self.native and kind != 'control_request' and (m.get('parent_tool_use_id') or m.get('agent_id')):
            # What an agent of its own says and does. The call that started it stands for all of that.
            if self.events and kind == 'user':
                self.returned(m)
            return
        self.check_limit(m)
        if 'session_id' in m:
            session = identifier(m['session_id'])
            # A copy reports its own ID, from the first message on.
            require(not self.session or self.fork or self.session == session, 'resume')
            # The first session ID may arrive after the user message.
            if not self.session and self.events is not None:
                self.save_session(session)
            self.session = session
        if kind == 'control_request':
            self.approve(m)
        elif self.events is None:
            return
        elif kind == 'system':
            if self.native:
                self.follow(m)
        elif kind == 'stream_event':
            self.speak()
            if self.meter:
                self.count_tokens(m['event'])
            delta = m['event'].get('delta', {})
            if 'text' in delta:
                self.delta(delta['text'])
        elif kind == 'assistant':
            self.speak()
            for item in m['message']['content']:
                if item.get('type') == 'tool_use':
                    self.call(item)
        elif kind == 'user':
            self.returned(m)
        elif kind == 'result':
            self.finish(m)

    def speak(self):
        """The main agent is in a turn, so its result is still to come."""
        if self.native:
            self.speaking, self.done, self.deadline = True, False, None

    def call(self, item):
        name, values = item['name'], item.get('input')
        if self.native and name in CLAUDE_AGENTS:
            values = values if isinstance(values, dict) else {}
            title = values.get('description') if name != 'Workflow' else values.get('name')
            if name == 'Workflow' and not nonempty(title):
                self.unnamed.add(item['id'])  # Its script names it. The start of the task tells.
                return
            name = f'{name}: {title}' if nonempty(title) else name
        self.tool(item['id'], name)

    def returned(self, m):
        """Tools gave their results. The call of an agent in the background only confirms the start."""
        content = (m.get('message') or {}).get('content')
        for item in content if isinstance(content, list) else ():
            if not isinstance(item, dict) or item.get('type') != 'tool_result':
                continue
            key, failed = item.get('tool_use_id'), item.get('is_error') is True
            tasks = [task for task, call in self.calls.items() if call == key]
            if not failed and self.background.intersection(tasks):
                continue
            for task in tasks:
                self.staff(task, False)
            if key in self.unnamed and ('tool', key) not in self.seen:
                self.tool(key, 'Workflow')
            self.end_tool(key, 'failed' if failed else 'done')

    def follow(self, m):
        """Claude's own agents and workflows. Its session is only idle once none of them is left."""
        kind, task = m.get('subtype'), m.get('task_id')
        if kind == 'session_state_changed':
            self.state = m.get('state') or ''
            if self.state == 'running':
                self.deadline = None
            elif self.state == 'idle':
                # Not every agent below another one reports its end.
                for key in self.crew - self.background:
                    self.staff(key, False)
            self.conclude()
        elif kind == 'background_tasks_changed':
            # The whole list each time, so it also corrects what went missing.
            live = {t['task_id'] for t in m['tasks'] if t.get('task_type') in CLAUDE_CREW and not t.get('ambient')}
            for gone in self.background - live:
                self.staff(gone, False)
            for key in live:
                self.staff(key, True)
            self.background = live
            self.conclude()
        elif kind == 'task_started' and m.get('task_type') in CLAUDE_CREW and not m.get('ambient'):
            call = m.get('tool_use_id')
            self.calls[identifier(task)] = call
            if m.get('is_backgrounded') is not False:
                self.background.add(task)
            if m.get('task_type') == 'local_workflow' and nonempty(call) and ('tool', call) not in self.seen:
                title = m.get('workflow_name') or m.get('description')
                self.tool(call, f'Workflow: {title}' if nonempty(title) else 'Workflow')
            self.staff(task, True)
        elif kind == 'task_updated' and task in self.calls and (m.get('patch') or {}).get('is_backgrounded') is True:
            self.background.add(task)
        elif kind == 'task_notification' and task in self.calls:
            self.reported = self.reported or task in self.background
            self.background.discard(task)
            self.staff(task, False)
            self.end_tool(self.calls[task], CLAUDE_ENDS.get(m.get('status')))

    def conclude(self):
        """The first result only ends the first turn. Every agent that reports later starts another one."""
        if self.speaking or not self.answers or self.state != 'idle' or self.background:
            return
        if self.reported or self.outbox:
            # The report was read in the last turn or starts one at once. A lost one must not hold the answer back.
            self.deadline = time.monotonic() + (30 if self.outbox else 10)
        self.done = not self.reported and not self.outbox

    def approve(self, m):
        req = m['request']
        key = identifier(m['request_id'])
        if not self.first('request', key, req):
            return
        require(self.answer is not None and self.session, 'inactive')
        allowed = False
        values = req.get('input')
        if req.get('subtype') == 'can_use_tool' and isinstance(values, dict):
            tool = req['tool_name']
            if 'tool_use_id' in req:
                require(self.first('control', identifier(req['tool_use_id']), req), 'protocol')
            if tool == 'AskUserQuestion':
                items = questions(values['questions'], 'question')
                replies = {q['question']: self.ask('question', q) for q in items}
                allowed = all(replies.values())
                values = dict(values, answers=replies)
            elif nonempty(tool) and values and tool not in self.denied():
                # Whoever chose this mode wants agents. What these do is asked like everything else.
                allowed = tool in CLAUDE_AGENTS or self.ask('permission', dict(tool=tool, input=values))
        if not allowed:
            self.end_tool(req.get('tool_use_id'), 'declined')
        result = dict(behavior='allow', updatedInput=values) if allowed else dict(behavior='deny', message='Declined')
        self.send(type='control_response', response=dict(subtype='success', request_id=key, response=result))

    def finish(self, m):
        usage = m.get('usage')
        if self.native:
            if self.ledger and m.get('modelUsage'):
                total = self.model_tokens(m['modelUsage'])
                self.count({key: max(0, total[key] - self.ledger[key]) for key in total})
        # Another result covers only its own turn. The stream above has counted both.
        elif self.meter and isinstance(usage, dict) and not self.answers:
            spent = tokens(usage, 'input_tokens', 'cache_read_input_tokens', 'output_tokens')
            spent['input'] += spent['cached'] + (observer.count(usage.get('cache_creation_input_tokens')) or 0)
            self.count(spent)
        require(not m.get('is_error') and m.get('subtype') == 'success', 'provider')
        if self.native and m.get('num_turns') == 0 and not m.get('result'):
            return  # One of several reports that the same turn answers. Its own result follows.
        if m.get('result') or not self.native or not self.answers:
            self.text = m.get('result') or self.text
            if nonempty(self.text):
                self.answers.append(self.text)
        # Without any word about its state nothing else could end the task.
        if self.native and self.state:
            self.speaking = self.reported = False
            self.conclude()
            return
        # A message that came as the turn ended gets a turn of its own.
        self.done = not self.outbox
        if self.outbox:
            self.deadline = time.monotonic() + 30


class RpcSession(Session):
    """Requests with numbered replies, as Codex and the ACP agents exchange them."""
    # What the CLI may ask of this client during a turn.
    requests = ()
    # Continues an earlier session. A refusal is about that session, not about the CLI.
    resume_method = ''
    quota_method = ''

    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.serial = 0

    @abstractmethod
    def request(self, method, p):
        """The user's decision on one of the requests above, in the CLI's own terms."""

    @abstractmethod
    def notice(self, method, p):
        """A message that expects no reply."""

    def identity(self, message):
        if 'id' in message:
            return 'request' if 'method' in message else 'response', message['id']
        return super().identity(message)

    def rpc(self, method, **params):
        self.serial += 1
        serial = self.serial
        self.send(id=serial, method=method, params=params)
        while True:
            m = self.receive()
            if 'method' not in m:
                require(m.get('id') == serial and ('result' in m) != ('error' in m), 'protocol')
                if 'error' in m:
                    raise Problem(self.refusal(method, m['error']))
                require(isinstance(m['result'], dict), 'protocol')
                return m['result']
            self.handle(m)

    def refusal(self, method, error):
        """What a refused request means for the task."""
        if error.get('code') == 401:
            return 'login'
        return 'resume' if method == self.resume_method else 'provider'

    def handle(self, m):
        method, p = m.get('method'), m.get('params', {})
        require(nonempty(method) and isinstance(p, dict) and 'result' not in m and 'error' not in m, 'protocol')
        if 'id' not in m:
            require(method not in self.requests, 'protocol')
            self.notice(method, p)
            return
        require(self.events is not None, 'inactive')
        if method in self.requests:
            self.send(id=m['id'], result=self.request(method, p))
        else:
            self.send(id=m['id'], error=dict(code=-32601, message='Unsupported'))

    def ask_quota(self, key):
        self.send(id=key, method=self.quota_method, params={})

    def quota_reply(self, message):
        return message.get('id'), message.get('result')


class CodexSession(RpcSession):
    """The Codex app-server."""
    agent = 'Codex'
    steerable = True
    forkable = True
    enforces_readonly = True
    parallel = True
    late_hook = 'codex_session'
    requests = CODEX_REQUESTS
    resume_method = 'thread/resume'
    quota_method = 'account/rateLimits/read'

    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.turn = ''
        # Commands and file changes of this turn, to compare with what an approval names.
        self.items = {}
        self.buckets = {}
        self.effort = self.profile.get('effort') or None
        # Tokens by thread, before this task and in it. Every agent that Codex starts itself has a thread of its own.
        self.before = {}
        self.threads = {}
        # How the last turn of each of these agents ended.
        self.ended = {}
        # The main agent has answered and waits for the last of them. Its earlier turns can still get their reports.
        self.resting = False
        self.rests = 0
        self.rest_until = 0
        self.past = set()

    def arguments(self):
        if self.native:
            return ['app-server', '-c', 'agents.enabled=true']
        # The catalog of a model turns its agents on, whatever the features say. Only the last key turns them off, also
        # for a thread that had them. In the user's own configuration the second one would win over it.
        return ['app-server', '--disable', 'multi_agent', '-c', 'features.multi_agent_v2=false', '-c', 'agents.enabled=false']

    def hello(self):
        self.rpc('initialize', clientInfo=dict(name='dgl', title='DGL', version='1'),
                 capabilities=dict(experimentalApi=True))
        self.send(method='initialized')

    def open(self, routes):
        self.hello()
        account = self.rpc('account/read', refreshToken=False).get('account')
        require(isinstance(account, dict) and account.get('type'), 'login')
        self.start_meter()
        entries = self.rpc('hooks/list', cwds=[self.cwd])['data']
        # Check the exact commands validated on disk. A different CLI's
        # observer or an unrelated trusted SessionStart is not sufficient.
        require(len(entries) == 1, 'codex_hooks')
        enabled = set()
        for hook in entries[0]['hooks']:
            route = hook['eventName'], hook.get('command')
            if hook.get('handlerType') == 'command' and route in routes:
                require(hook.get('enabled') is True and hook.get('trustStatus') in ('trusted', 'managed'),
                        'codex_hooks')
                enabled.add(route)
        require(routes and enabled == routes, 'codex_hooks')
        models, details, cursor = {}, {}, None
        for _ in range(32):
            page = self.rpc('model/list', **({'cursor': cursor} if cursor else {}))
            models.update({x['model']: [e['reasoningEffort'] for e in x['supportedReasoningEfforts']]
                           for x in page['data'] if not x.get('hidden')})
            details.update({x['model']: x for x in page['data']})
            cursor = page.get('nextCursor')
            if not cursor:
                break
        options = dict(cwd=self.cwd)
        if self.profile:
            matching(self.profile, models)
            model = details[self.profile['model']]
            options.update(model=model['model'])
            if self.native and model.get('multiAgentVersion') in ('v2', 'v3'):
                # A thread remembers that its agents were off, and a resumed one would stay that way.
                options.update(config={'features.multi_agent_v2': True})
            if self.native and 'ultra' in models[model['model']]:
                # The model decides itself when to start agents then. The others only follow the prompt.
                self.effort = 'ultra'
        thread = self.thread(options)
        session = identifier(thread['thread']['id'])
        require(not self.session or self.fork or self.session == session, 'resume')
        if self.profile and not self.effort and thread.get('reasoningEffort') == 'ultra':
            # Left over from a request with agents.
            self.effort = model.get('defaultReasoningEffort')
        self.session = session
        return models

    def thread(self, options):
        modes = list(CODEX_MODES)
        for mode in modes[modes.index(self.mode):]:
            # Always name the reviewer. A resumed thread may have run in another mode.
            options.update(CODEX_MODES[mode], **(dict(sandbox='read-only') if self.readonly else {}))
            try:
                if self.session and self.fork:
                    thread = self.rpc('thread/fork', threadId=self.session, ephemeral=True, excludeTurns=True, **options)
                elif self.session:
                    thread = self.rpc('thread/resume', threadId=self.session, **options)
                else:
                    thread = self.rpc('thread/start', ephemeral=self.fork or not self.profile, **options)
                break
            except Problem as exc:
                # An organization can refuse a mode. No input has been sent yet.
                if mode is None or str(exc) not in ('provider', 'resume'):
                    raise
        if self.mode:
            policy, reviewer = thread.get('approvalPolicy'), thread.get('approvalsReviewer')
            if policy == 'never' and (thread.get('sandbox') or {}).get('type') == 'dangerFullAccess':
                self.effective = 'yolo'
            else:
                self.effective = 'auto' if (policy, reviewer) == ('on-request', 'auto_review') else 'limited'
        return thread

    def refusal(self, method, error):
        code = super().refusal(method, error)
        return 'login' if method == 'account/read' else code

    def begin(self, prompt):
        result = self.rpc('turn/start', threadId=self.session,
                          input=[dict(type='text', text=prompt, text_elements=[])], effort=self.effort)
        self.turn = identifier(result['turn']['id'])

    def submit(self, prompt):
        self.begin(prompt)
        # Drain startup notices (including MCP) while waiting for the
        # hook. The first turn item or request must already have proof.
        self.hook_deadline = time.monotonic() + 25

    def steer(self, seq, text):
        key = 'note-' + uid()
        self.outbox[key] = seq
        self.send(id=key, method='turn/steer', params=dict(
            threadId=self.session, expectedTurnId=self.turn, input=[dict(type='text', text=text, text_elements=[])]))

    def receive_note(self, message):
        key = message.get('id')
        if not isinstance(key, str) or key not in self.outbox or 'method' in message:
            return False
        # What Codex accepts, it answers within this turn. What it refuses, it has not read.
        taken = 'result' in message
        self.inbox.settle(self.outbox.pop(key), taken)
        self.steerable = self.steerable and taken
        return True

    def parse_quota(self, data):
        self.buckets = data.get('rateLimitsByLimitId') or {'codex': data['rateLimits']}
        return codex_quota(self.buckets)

    def read_quota(self):
        self.hello()
        return self.parse_quota(self.rpc(self.quota_method))

    def check_scope(self, p, completed=False):
        turn = p['turn']['id'] if completed else p.get('turnId')
        require(self.turn and p.get('threadId') == self.session and turn == self.turn, 'protocol')
        self.check_turn_hook(required=True)

    def foreign(self, p):
        """From an agent that Codex started itself. This process serves no other thread."""
        return p.get('threadId') != self.session and nonempty(p.get('threadId'))

    def request(self, method, p):
        if self.foreign(p):
            self.check_turn_hook(required=True)
        else:
            self.check_scope(p)
        key = identifier(p['itemId'])
        if method == 'item/tool/requestUserInput':
            items = questions(p['questions'], 'id')
            require(self.first('question', key, items), 'protocol')
            answers = {}
            for q in items:
                value = self.ask('question', q)
                answers[q['id']] = dict(answers=[value] if value else [])
            return dict(answers=answers)
        if method == 'item/permissions/requestApproval':
            permissions = p.get('permissions')
            allow = explicit_permissions(permissions) and self.first(method, key, p) and self.ask('permission', p)
            return dict(permissions=permissions if allow else {}, scope='turn')
        item = self.items.get(key, {})
        if method == 'item/fileChange/requestApproval':
            changes = item.get('changes')
            valid = (item.get('type') == 'fileChange' and isinstance(changes, list) and changes and
                     all(nonempty(c.get('path')) for c in changes))
            details = dict(p, changes=changes)
        else:
            command = p.get('command') or item.get('command')
            network = p.get('networkApprovalContext')
            if network is not None:
                valid = isinstance(network, dict) and nonempty(network.get('host')) and nonempty(network.get('protocol'))
            else:
                valid = nonempty(command) and item.get('command', command) == command
            valid = (valid and item.get('type', 'commandExecution') == 'commandExecution'
                     and p.get('kind', 'command') == 'command')
            if p.get('additionalPermissions') is not None:
                valid = valid and explicit_permissions(p['additionalPermissions'])
            details = dict(p, command=command)
        decisions = p.get('availableDecisions')
        if decisions is not None:
            valid = valid and isinstance(decisions, list) and 'accept' in decisions
        allow = valid and self.first(method, p.get('approvalId') or key, p) and self.ask('permission', details)
        return dict(decision='accept' if allow else 'decline')

    def notice(self, method, p):
        if self.events is None:
            return
        if method in ('thread/tokenUsage/updated', 'account/rateLimits/updated'):
            if self.meter:
                self.read_meter(method, p)
        elif self.foreign(p):
            self.follow(method, p)
        elif method == 'turn/started' and self.resting:
            # An agent that reports can wake the main agent before this client does.
            self.past.add(self.turn)
            self.turn, self.resting, self.steerable = identifier(p['turn']['id']), False, True
        elif p.get('turnId') in self.past:
            return
        elif method in ('item/agentMessage/delta', 'item/started', 'item/completed', 'turn/completed', 'error'):
            self.check_scope(p, method == 'turn/completed')
            self.event(method, p)

    def follow(self, method, p):
        """Codex's own agents. Their words and tools stay with them, except for what an approval needs."""
        thread = p['threadId']
        if method == 'item/started' and p['item'].get('type') in ('fileChange', 'commandExecution'):
            self.items[identifier(p['item']['id'])] = p['item']
        elif method == 'turn/started':
            self.ended.pop(thread, None)
            self.staff(thread, True)
        elif method in ('turn/completed', 'thread/closed'):
            self.dismiss(thread, TOOL_ENDS.get((p.get('turn') or {}).get('status')))

    def recruit(self, thread, title):
        """The main agent started this one. Its first turn can already be over."""
        self.tool('agent:' + identifier(thread), f'Agent: {title}' if nonempty(title) else 'Agent')
        if thread in self.ended:
            self.end_tool('agent:' + thread, self.ended[thread])
        else:
            self.staff(thread, True)

    def dismiss(self, thread, state):
        self.ended[thread] = state
        self.end_tool('agent:' + thread, state)
        self.staff(thread, False)
        # Codex hands its report to the main agent only after this.
        self.rest_until = time.monotonic() + 1

    def forward(self):
        """The answer came before the last agent had ended. The main agent still has to see what that one did."""
        if self.resting and not self.crew and time.monotonic() >= self.rest_until:
            self.resting = False
            self.rests += 1
            self.past.add(self.turn)
            self.begin(CODEX_REST)
            self.steerable = True
        super().forward()

    def read_meter(self, method, p):
        try:
            if method == 'account/rateLimits/updated':
                # A sparse update. A missing window means unchanged, not unlimited.
                data = {key: value for key, value in p['rateLimits'].items() if value is not None}
                bucket = data.get('limitId') or 'codex'
                self.buckets[bucket] = dict(self.buckets.get(bucket, {}), **data)
                limits = codex_quota(self.buckets)
                if limits:
                    self.meter('limits', limits)
            else:
                # The thread's running total includes every earlier turn.
                fields = 'inputTokens', 'cachedInputTokens', 'outputTokens'
                total, last = (tokens(p['tokenUsage'][key], *fields) for key in ('total', 'last'))
                thread = identifier(p['threadId'])
                if self.foreign(p) or p['turnId'] == self.turn:
                    before = self.before.setdefault(thread, {key: total[key] - last[key] for key in total})
                    self.threads[thread] = {key: max(0, total[key] - before[key]) for key in total}
                    self.count({key: sum(item[key] for item in self.threads.values()) for key in total})
        except (KeyError, TypeError, AttributeError, Problem):
            pass

    def limited(self, info):
        if isinstance(info, dict):
            failed = info.get('responseTooManyFailedAttempts')
            return isinstance(failed, dict) and failed.get('httpStatusCode') == 429
        return info in CODEX_LIMITS

    def event(self, method, p):
        if method == 'item/agentMessage/delta':
            self.delta(p['delta'])
        elif method == 'item/started':
            item = p['item']
            if item['type'] == 'subAgentActivity':
                if item['kind'] == 'started':
                    self.recruit(item['agentThreadId'], (item.get('agentPath') or '').rsplit('/', 1)[-1])
                elif item['kind'] == 'interrupted':
                    self.dismiss(identifier(item['agentThreadId']), 'stopped')
            elif item['type'] == 'collabAgentToolCall':
                self.tool(identifier(item['id']), item.get('tool') or item['type'])
            elif item['type'] not in ('agentMessage', 'userMessage', 'reasoning'):
                key = identifier(item['id'])
                if item['type'] in ('fileChange', 'commandExecution'):
                    require(key not in self.items or self.items[key] == item, 'protocol')
                    self.items[key] = item
                self.tool(key, item.get('command', item['type']))
        elif method == 'item/completed' and p['item']['type'] == 'agentMessage':
            if p['item'].get('phase') == 'final_answer' or not self.text:
                self.text = p['item']['text']
                if p['item'].get('phase') == 'final_answer' and nonempty(self.text) and self.answers[-1:] != [self.text]:
                    self.answers.append(self.text)
        elif method == 'item/completed':
            if p['item']['type'] == 'collabAgentToolCall' and p['item'].get('tool') == 'spawnAgent':
                for thread in p['item'].get('receiverThreadIds') or []:
                    self.recruit(thread, ' '.join((p['item'].get('prompt') or '').split())[:80])
            # Web searches and other items without a status only tell that they are over.
            self.end_tool(p['item'].get('id'), TOOL_ENDS.get(p['item'].get('status'), 'done'))
        elif method == 'error':
            if p['error'].get('codexErrorInfo') == 'unauthorized':
                raise Problem('login')
            require(p.get('willRetry') is not False or not self.limited(p['error'].get('codexErrorInfo')),
                    'usage_limit')
        elif method == 'turn/completed':
            turn = p['turn']
            if (turn.get('error') or {}).get('codexErrorInfo') == 'unauthorized':
                raise Problem('login')
            require(turn['status'] == 'completed' or not self.limited((turn.get('error') or {}).get('codexErrorInfo')),
                    'usage_limit')
            require(turn['status'] == 'completed', 'provider')
            if self.crew and self.rests < 3:
                # Ending now would stop them halfway through a file. New messages wait for the next turn.
                self.resting, self.steerable = True, False
                return
            self.done = True
            if self.outbox:
                self.deadline = time.monotonic() + 10


class AcpSession(RpcSession):
    """The Agent Client Protocol. It has no portable read-only mode and only a next turn."""
    requests = ACP_REQUESTS
    resume_method = 'session/load'

    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.commands = set()

    def session_options(self):
        return dict(cwd=self.cwd, mcpServers=[])

    def apply_mode(self, data):
        """For an agent whose permission mode belongs to the open session."""

    @abstractmethod
    def fetch_quota(self):
        """Read the limits now, on a connection that has said hello."""

    def send(self, **message):
        super().send(**message, jsonrpc='2.0')

    def take(self):
        message = super().take()
        require(message.get('jsonrpc') == '2.0', 'protocol')
        return message

    def hello(self, **capabilities):
        return self.rpc('initialize', protocolVersion=1, clientInfo=dict(name='dgl', title='DGL', version='1'),
                        clientCapabilities=capabilities)

    def open(self, routes):
        hello = self.hello(elicitation=dict(form={}))
        require(type(hello.get('protocolVersion')) is int and hello['protocolVersion'] == 1, 'protocol')
        caps = hello['agentCapabilities']
        require(caps.get('loadSession') is True, 'protocol')
        self.start_meter()
        opts = self.session_options()
        if self.session:
            data = self.rpc('session/load', sessionId=self.session, **opts)
            require(data.get('sessionId', self.session) == self.session, 'resume')
        else:
            data = self.rpc('session/new', **opts)
            self.session = identifier(data['sessionId'])
        self.apply_mode(data)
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

    def refusal(self, method, error):
        if method == 'session/prompt' and (error.get('code') == 429 or ACP_LIMIT.search(
                encode([error.get('message'), error.get('data')]))):
            return 'usage_limit'
        return 'login' if error.get('code') == -32000 else super().refusal(method, error)

    def submit(self, prompt):
        """ACP streams output and permission requests inside session/prompt."""
        if self.late_hook:
            self.hook_deadline = time.monotonic() + 25
        try:
            result = self.rpc('session/prompt', sessionId=self.session, prompt=[dict(type='text', text=prompt)])
            self.check_turn_hook(required=True)
            require(result.get('stopReason') == 'end_turn', 'provider')
        except Problem as exc:
            if str(exc) == 'provider' and self.meter and self.confirm_limit():
                raise Problem('usage_limit') from None
            raise
        self.count_tokens(result)
        self.done = True

    def read_quota(self):
        self.hello()
        return self.fetch_quota()

    def confirm_limit(self):
        """An ACP prompt failed for an unnamed reason. Only a spent allowance makes it a limit."""
        self.deadline, self.hook_deadline = time.monotonic() + 15, None
        try:
            limits = self.fetch_quota()
        except (Problem, KeyError, TypeError, ValueError, AttributeError, OverflowError):
            return False
        if limits:
            self.meter('limits', limits)
        resets = exhausted(limits, self.profile['model'])
        self.resets = resets or 0
        return resets is not None

    def count_tokens(self, data):
        """AGY reports the turn so far in its own metadata. Other agents may use the ACP draft's field."""
        data = data if isinstance(data, dict) else {}
        own = (data.get('_meta') or {}).get('antigravity') or {}
        usage = own.get('turnUsage') or data.get('usage')
        if self.meter and isinstance(usage, dict):
            spent = tokens(usage, 'inputTokens', 'cachedReadTokens', 'outputTokens')
            total = observer.count(usage.get('totalTokens')) or 0
            # Reasoning and cached input are listed apart from the two sums in some versions.
            thought = observer.count(usage.get('thoughtTokens')) or 0
            if total >= spent['input'] + spent['output'] + thought:
                spent['output'] += thought
            spent['input'] = max(spent['input'], total - spent['output'])
            self.count(spent)

    def notice(self, method, p):
        if method != 'session/update':
            return
        if p.get('update', {}).get('sessionUpdate') == 'available_commands_update':
            self.commands = {c.get('name') for c in p['update'].get('availableCommands') or [] if isinstance(c, dict)}
            return
        if self.events is None:
            # Loading a session can replay its entire history before the RPC returns.
            return
        require(p.get('sessionId') == self.session, 'protocol')
        update = p['update']
        kind = update['sessionUpdate']
        if kind in ('agent_message_chunk', 'agent_thought_chunk', 'tool_call', 'tool_call_update'):
            self.check_turn_hook(required=True)
        if kind == 'agent_message_chunk':
            if update['content']['type'] == 'text':
                self.delta(update['content']['text'])
        elif kind in ('tool_call', 'tool_call_update'):
            if kind == 'tool_call':
                self.tool(update['toolCallId'], update['title'])
            # Agents need not report an end, and an update can change anything else.
            if update.get('status') in ('completed', 'failed'):
                self.end_tool(update.get('toolCallId'), TOOL_ENDS[update['status']])
        elif kind == 'usage_update':
            self.count_tokens(update)

    def request(self, method, p):
        require(p.get('sessionId') == self.session, 'protocol')
        self.check_turn_hook(required=True)
        if method == 'elicitation/create':
            # Only the single plain-text field that the question card can display and validate.
            schema = p.get('requestedSchema', {})
            fields = schema.get('properties', {})
            if (p.get('mode') != 'form' or not nonempty(p.get('message')) or 'requestId' in p or
                    schema.get('type') != 'object' or not isinstance(fields, dict) or len(fields) != 1):
                return dict(action='decline')
            name, field = next(iter(fields.items()))
            if (not nonempty(name) or field.get('type') != 'string' or
                    set(field) - {'type', 'title', 'description', 'enum'} or
                    schema.get('required', [name]) != [name]):
                return dict(action='decline')
            choices = field.get('enum')
            if choices is not None and not (isinstance(choices, list) and choices and all(map(nonempty, choices))):
                return dict(action='decline')
            value = self.ask('question', dict(question=p['message'], field=name, schema=field))
            if value and (choices is None or value in choices):
                return dict(action='accept', content={name: value})
            return dict(action='decline')

        options, call = p['options'], p['toolCall']
        require(isinstance(options, list) and isinstance(call, dict), 'protocol')
        matches = [o for o in options if o.get('kind') == 'allow_once']
        ids = [o.get('optionId') for o in options]
        if (len(matches) == 1 and all(map(nonempty, ids)) and len(set(ids)) == len(ids)
                and all(o.get('kind') in ('allow_once', 'allow_always', 'reject_once', 'reject_always') for o in options)
                and nonempty(call.get('title')) and nonempty(call.get('toolCallId'))
                and self.first('permission', call['toolCallId'], call) and self.ask('permission', call)):
            return dict(outcome=dict(outcome='selected', optionId=matches[0]['optionId']))
        self.end_tool(call.get('toolCallId'), 'declined')
        return dict(outcome=dict(outcome='cancelled'))


class AgySession(AcpSession):
    agent = 'Agy'
    quota_per_model = True
    late_hook = 'agy_session'

    def arguments(self):
        return ['acp', '--dangerously-skip-permissions' if self.mode == 'yolo' else '--sandbox']

    def challenge(self):
        return 'Agy:resume' if self.session else self.agent

    def apply_mode(self, data):
        if self.mode != 'auto' and not self.readonly:
            return
        # Loading a session resets its mode, and some accounts have no auto mode.
        offered = {x.get('id') for x in (data.get('modes') or {}).get('availableModes', [])}
        # Its own plan mode is a help, not a promise. Whatever it still asks for is declined here.
        modes = (('plan', None),) if self.readonly else (('auto', 'auto'), ('accept-edits', 'edits'))
        self.effective = None if self.readonly else 'limited'
        for mode, effective in modes:
            if mode in offered:
                try:
                    self.rpc('session/set_mode', sessionId=self.session, modeId=mode)
                except Problem as exc:
                    if str(exc) != 'provider':
                        raise
                    continue
                self.effective = effective
                break

    def start_meter(self):
        """Its limits take a session of their own, so they are not read beside a task."""

    def fetch_quota(self):
        """/usage runs inside the CLI and spends no model turn. Never send it as a prompt to one without it."""
        self.session = identifier(self.rpc('session/new', cwd=self.cwd, mcpServers=[])['sessionId'])
        while 'usage' not in self.commands:
            self.handle(self.receive())
        self.text, self.events, self.answer = '', lambda *_: None, None
        self.rpc('session/prompt', sessionId=self.session, prompt=[dict(type='text', text='/usage')])
        return agy_quota(self.text)


class GrokSession(AcpSession):
    agent = 'Grok'
    quota_method = '_x.ai/billing'

    def arguments(self):
        return ['--no-auto-update', 'agent', *(['--always-approve'] if self.mode == 'yolo' else []), 'stdio']

    def session_options(self):
        options = super().session_options()
        if self.mode or self.readonly:
            options['_meta'] = GROK_MODES[self.mode or 'ask']
        return options

    def submit(self, prompt):
        """Grok only writes its counts to the session's own files."""
        before = len(self.turns())
        super().submit(prompt)
        found = [tokens(t, 'inputTokens', 'cachedReadTokens', 'outputTokens') for t in self.turns()[before:]]
        if found:
            self.count({key: sum(t[key] for t in found) for key in found[0]})

    def turns(self):
        usage = observer.grok_files(self.session)[1] if self.meter else None
        turns = usage.get('turns') if isinstance(usage, dict) else None
        return [t for t in turns if isinstance(t, dict)] if isinstance(turns, list) else []

    def parse_quota(self, data):
        return grok_quota(data)

    def fetch_quota(self):
        return self.parse_quota(self.rpc(self.quota_method))


# A new agent needs a class here. Nothing falls back to another agent's protocol.
SESSIONS = {kind.agent: kind for kind in (CodexSession, ClaudeSession, AgySession, GrokSession)}


def traits(agent):
    """What callers may rely on. An agent that this version does not know promises nothing."""
    return SESSIONS.get(agent, Session)


def Protocol(agent, *args, **kwargs):
    """Open a session with this agent. The arguments are those of Session."""
    require(agent in SESSIONS)
    return SESSIONS[agent](*args, **kwargs)
