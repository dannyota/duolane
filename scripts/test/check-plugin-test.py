import json
import pathlib
import subprocess
import sys
import tempfile
import unittest

REPO = pathlib.Path(__file__).resolve().parents[2]
CHECK = REPO / 'scripts' / 'check-plugin.py'
HOOKS = {'hooks': {'PostToolUse': [{'matcher': '^mcp__plugin_duolane_agy__agy_send_(message|review)$', 'hooks': [{'type': 'command', 'command': 'duolane agy notify --help >/dev/null 2>&1 || exit 0; exec duolane agy notify --timeout-secs 86340', 'asyncRewake': True, 'timeout': 86400}]}]}}
SERVER = {'command': 'duolane', 'args': ['agy', 'mcp'], 'env': {'DUOLANE_AGY_TASK_HOOK': '1'}}
TOOLS = ['Read', 'Grep', 'Glob'] + ['mcp__plugin_duolane_agy__agy_' + name for name in ('create_review_session', 'get_review_session', 'send_review', 'get_status', 'cancel')]


class PluginCheck(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = pathlib.Path(self.temp.name)
        self.write('.claude-plugin/marketplace.json', json.dumps({'name': 'duolane', 'owner': {'name': 'owner'}, 'plugins': [{'name': 'duolane', 'source': './plugin'}]}))
        self.write('plugin/.claude-plugin/plugin.json', json.dumps({'name': 'duolane', 'description': 'description', 'author': {'name': 'author'}, 'version': '1.2.3'}))
        self.write('plugin/.mcp.json', json.dumps({'mcpServers': {'agy': SERVER}}))
        self.write('plugin/hooks/hooks.json', json.dumps(HOOKS))
        self.write('plugin/skills/agy-review/SKILL.md', '---\nname: agy-review\ndescription:\n  A folded\n  description\n---\n')
        self.write('plugin/agents/agy-reviewer.md', '---\nname: agy-reviewer\ndescription: Review\nmodel: sonnet\ntools: ' + ', '.join(TOOLS) + '\n---\n')
        self.write('Cargo.toml', '[package]\nversion = "1.2.3"\n')
        self.write('src/agy/mcp.rs', 'const TOOLS: &[Tool] = &[\n' + '\n'.join('    Tool { name: "' + tool + '", op: "x", schema: x },' for tool in ['agy_send_message'] + [tool.split('__')[-1] for tool in TOOLS[3:]]) + '\n];\n')

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)

    def run_check(self):
        return subprocess.run([sys.executable, '-I', str(CHECK), str(self.root)], capture_output=True, text=True)

    def test_valid_and_yaml_list(self):
        self.assertEqual(self.run_check().returncode, 0)
        self.write('plugin/agents/agy-reviewer.md', '---\nname: reviewer\ndescription: Review\nmodel: sonnet\ntools:\n' + ''.join('  - ' + tool + '\n' for tool in TOOLS) + '---\n')
        self.assertEqual(self.run_check().returncode, 0)

    def test_agent_model_must_be_sonnet(self):
        agent = 'plugin/agents/agy-reviewer.md'
        original = (self.root / agent).read_text()
        for model in ('', 'model: opus\n'):
            with self.subTest(model=model):
                self.write(agent, original.replace('model: sonnet\n', model))
                result = self.run_check()
                self.assertNotEqual(result.returncode, 0)
                self.assertIn('agent: model must be sonnet', result.stdout)
        self.write(agent, original)
        self.assertEqual(self.run_check().returncode, 0)

    def test_invalid_rules(self):
        cases = {
            'marketplace name': ('.claude-plugin/marketplace.json', {'name': 'wrong', 'owner': {'name': 'owner'}, 'plugins': [{'name': 'duolane', 'source': './plugin'}]}),
            'marketplace owner': ('.claude-plugin/marketplace.json', {'name': 'duolane', 'plugins': [{'name': 'duolane', 'source': './plugin'}]}),
            'marketplace plugins': ('.claude-plugin/marketplace.json', {'name': 'duolane', 'owner': {'name': 'owner'}, 'plugins': []}),
            'plugin name': ('plugin/.claude-plugin/plugin.json', {'name': 'wrong', 'description': 'x', 'author': {'name': 'x'}, 'version': '1.2.3'}),
            'plugin description': ('plugin/.claude-plugin/plugin.json', {'name': 'duolane', 'author': {'name': 'x'}, 'version': '1.2.3'}),
            'plugin author': ('plugin/.claude-plugin/plugin.json', {'name': 'duolane', 'description': 'x', 'version': '1.2.3'}),
            'plugin version': ('plugin/.claude-plugin/plugin.json', {'name': 'duolane', 'description': 'x', 'author': {'name': 'x'}, 'version': '2'}),
            'server': ('plugin/.mcp.json', {'mcpServers': {'agy': {**SERVER, 'args': ['wrong']}}}),
            'server env value': ('plugin/.mcp.json', {'mcpServers': {'agy': {**SERVER, 'env': {'DUOLANE_AGY_TASK_HOOK': '0'}}}}),
            'server env extra': ('plugin/.mcp.json', {'mcpServers': {'agy': {**SERVER, 'env': {'DUOLANE_AGY_TASK_HOOK': '1', 'OTHER': '1'}}}}),
            'server env missing': ('plugin/.mcp.json', {'mcpServers': {'agy': {'command': 'duolane', 'args': ['agy', 'mcp']}}}),
            'hooks matcher anchor': ('plugin/hooks/hooks.json', json.loads(json.dumps(HOOKS).replace('^mcp', 'mcp'))),
            'hooks command': ('plugin/hooks/hooks.json', json.loads(json.dumps(HOOKS).replace('86340', '600'))),
            'hooks guard': ('plugin/hooks/hooks.json', json.loads(json.dumps(HOOKS).replace('exec duolane', 'duolane'))),
            'hooks async type': ('plugin/hooks/hooks.json', json.loads(json.dumps(HOOKS).replace('true', '1'))),
            'hooks timeout type': ('plugin/hooks/hooks.json', json.loads(json.dumps(HOOKS).replace('86400', '86400.0'))),
            'hooks missing': ('plugin/hooks/hooks.json', {}),
            'skill front matter': ('plugin/skills/agy-review/SKILL.md', 'not front matter'),
            'invalid quoted scalar': ('plugin/skills/agy-review/SKILL.md', '---\nname: "unterminated\n---\n'),
            'empty front matter': ('plugin/skills/agy-review/SKILL.md', '---\n---\n'),
            'agent front matter': ('plugin/agents/agy-reviewer.md', '---\ninvalid\n---\n'),
            'agent tools': ('plugin/agents/agy-reviewer.md', '---\nname: x\nmodel: sonnet\ntools: Read\n---\n'),
            'adapter tools': ('src/agy/mcp.rs', ''),
            'crate version': ('Cargo.toml', '[package]\nname = "x"\n'),
        }
        for name, (path, content) in cases.items():
            with self.subTest(rule=name):
                original = (self.root / path).read_text()
                self.write(path, json.dumps(content) if isinstance(content, dict) else content)
                result = self.run_check()
                self.assertNotEqual(result.returncode, 0, name)
                self.assertTrue(result.stdout.strip() or result.stderr.strip(), name)
                self.write(path, original)

    def test_rejects_unsafe_frontmatter_and_json(self):
        agent = 'plugin/agents/agy-reviewer.md'
        prefix = '---\nname: reviewer\nmodel: sonnet\ntools:\n'
        valid = ''.join('  - ' + tool + '\n' for tool in TOOLS)
        for bad in [
            prefix + '  - Read, Grep\n' + ''.join('  - ' + t + '\n' for t in TOOLS[2:]) + '---\n',
            prefix + valid + 'description: "broken" trailing\n---\n',
            '---\nname: reviewer\nmodel: sonnet\ntools: Read, "Grep", ' + ', '.join(TOOLS[2:]) + '\n---\n',
            prefix + valid + 'description: trailing:\n---\n',
            prefix + valid + 'description: control\x01character\n---\n',
            prefix + valid + 'description: *missing\n---\n',
            prefix + valid + 'description: |bad\n---\n',
            prefix + valid + 'name: duplicate\n---\n',
            prefix + valid + '\n---\n',
            prefix + valid + '# comment\n---\n',
            prefix + valid + 'description:\n   wrong indent\n---\n',
            prefix + valid + 'description: words\n  - invalid nested list\n---\n',
        ]:
            with self.subTest(frontmatter=bad):
                self.write(agent, bad)
                self.assertNotEqual(self.run_check().returncode, 0)
        self.write(agent, '---\nname: reviewer\nmodel: sonnet\ntools: ' + ', '.join(TOOLS) + '\n---\n')
        for path, data in [
            ('plugin/.mcp.json', '{"extra":NaN,"mcpServers":{"agy":' + json.dumps(SERVER) + '}}'),
            ('plugin/.mcp.json', '{"extra":Infinity,"mcpServers":{"agy":' + json.dumps(SERVER) + '}}'),
            ('plugin/.mcp.json', '{"mcpServers":{},"mcpServers":{"agy":' + json.dumps(SERVER) + '}}'),
            ('plugin/hooks/hooks.json', json.dumps(HOOKS).replace('"asyncRewake"', '"timeout": 1, "asyncRewake"', 1)),
            ('plugin/hooks/hooks.json', '{"extra":NaN,' + json.dumps(HOOKS)[1:]),
            ('plugin/.claude-plugin/plugin.json', '{"name":"bad","name":"duolane","description":"x","author":{"name":"x"},"version":"1.2.3"}'),
            ('.claude-plugin/marketplace.json', '{"name":"bad","name":"duolane","owner":{"name":"x"},"plugins":[{"name":"duolane","source":"./plugin"}]}'),
            ('plugin/.mcp.json', json.dumps({'mcpServers': {'agy': {**SERVER, 'type': 'sse'}}})),
        ]:
            original = (self.root / path).read_text()
            self.write(path, data)
            self.assertNotEqual(self.run_check().returncode, 0)
            self.write(path, original)

    def test_adapter_requires_registry_entry(self):
        path = self.root / 'src/agy/mcp.rs'
        text = path.read_text()
        for name in ('agy_send_review', 'agy_send_message'):
            with self.subTest(tool=name):
                self.write('src/agy/mcp.rs', '\n'.join(line for line in text.splitlines() if name not in line) + '\n{"name":"' + name + '"}\n')
                self.assertNotEqual(self.run_check().returncode, 0)
        self.write('src/agy/mcp.rs', text)
        self.assertEqual(self.run_check().returncode, 0)

    def test_missing_file(self):
        (self.root / 'plugin/skills/agy-review/SKILL.md').unlink()
        self.assertNotEqual(self.run_check().returncode, 0)


class ShippedHookCommand(unittest.TestCase):
    INPUT = '{"hook_event_name":"PostToolUse"}'

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = pathlib.Path(self.temp.name)
        self.bin = self.root / 'bin'
        self.bin.mkdir()
        hooks = json.loads((REPO / 'plugin/hooks/hooks.json').read_text())
        self.command = hooks['hooks']['PostToolUse'][0]['hooks'][0]['command']

    def fake(self, body):
        path = self.bin / 'duolane'
        path.write_text('#!/bin/sh\n' + body)
        path.chmod(0o755)

    def run_hook(self):
        return subprocess.run(
            ['/bin/sh', '-c', self.command],
            input=self.INPUT,
            capture_output=True,
            text=True,
            env={'PATH': str(self.bin)},
            cwd=self.root,
            timeout=30,
        )

    def test_binary_without_notify_exits_zero_and_silent(self):
        ran = self.root / 'notify-ran'
        self.fake(
            'if [ "$1" = agy ] && [ "$2" = notify ] && [ "$3" = --help ]; then\n'
            '  echo "error: unrecognized subcommand notify" >&2\n'
            '  exit 2\n'
            'fi\n'
            f'echo ran > {ran}\n'
            'exit 2\n'
        )
        result = self.run_hook()
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stdout, '')
        self.assertEqual(result.stderr, '')
        self.assertFalse(ran.exists())

    def test_binary_with_notify_gets_the_input_and_returns_its_exit_code(self):
        received = self.root / 'received'
        arguments = self.root / 'arguments'
        self.fake(
            'if [ "$3" = --help ]; then\n'
            '  echo usage\n'
            '  exit 0\n'
            'fi\n'
            f'/bin/cat > {received}\n'
            f'echo "$@" > {arguments}\n'
            'exit 2\n'
        )
        result = self.run_hook()
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, '')
        self.assertEqual(received.read_text(), self.INPUT)
        self.assertEqual(arguments.read_text(), 'agy notify --timeout-secs 86340\n')


if __name__ == '__main__':
    unittest.main()
