import json
import pathlib
import re
import sys
import tomllib

ROOT = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else pathlib.Path(__file__).resolve().parent.parent
PREFIX = 'mcp__plugin_duolane_agy__'
TOOLS = {'Read', 'Grep', 'Glob'} | {PREFIX + 'agy_' + name for name in ('create_review_session', 'get_review_session', 'send_review', 'get_status', 'cancel')}
HOOKS = {
    'hooks': {
        'PostToolUse': [
            {
                'matcher': '^' + PREFIX + 'agy_send_(message|review)$',
                'hooks': [
                    {
                        'type': 'command',
                        'command': 'duolane agy notify --help >/dev/null 2>&1 || exit 0; exec duolane agy notify --timeout-secs 86340',
                        'asyncRewake': True,
                        'timeout': 86400,
                    }
                ],
            }
        ]
    }
}
SERVER_ENV = {'DUOLANE_AGY_TASK_HOOK': '1'}
SEND_TOOLS = {'agy_send_message', 'agy_send_review'}
errors = []


def fail(message):
    errors.append(message)


def read(path):
    try:
        return (ROOT / path).read_text(encoding='utf-8')
    except (OSError, UnicodeError) as error:
        fail(f'{path}: {error}')
        return None


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f'duplicate JSON key: {key}')
        result[key] = value
    return result


def reject_constant(value):
    raise ValueError(f'invalid JSON constant: {value}')


def json_file(path):
    text = read(path)
    if text is None:
        return {}
    try:
        value = json.loads(text, object_pairs_hook=unique_object, parse_constant=reject_constant)
        if not isinstance(value, dict):
            raise ValueError('expected an object')
        return value
    except (ValueError, json.JSONDecodeError) as error:
        fail(f'{path}: {error}')
        return {}


def present(value):
    return isinstance(value, str) and bool(value.strip())


def frontmatter(path):
    text = read(path)
    if text is None:
        return {}
    lines = text.split('\n')
    if not lines or lines[0] != '---' or '---' not in lines[1:]:
        fail(f'{path}: missing front matter')
        return {}
    end = lines.index('---', 1)
    result = {}
    current = None
    def plain(value):
        return bool(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9 .,;()_/'-]*", value)) and ': ' not in value and not value.endswith(':')

    for line in lines[1:end]:
        if not line or '\t' in line:
            fail(f'{path}: invalid front matter')
            return {}
        item = re.fullmatch(r'  - ([A-Za-z0-9_]+)', line)
        if item and current == 'tools' and isinstance(result[current], list):
            result[current].append(item.group(1))
            continue
        continuation = re.fullmatch(r'  (\S(?:.*\S)?)', line)
        if continuation and current and current != 'tools' and isinstance(result[current], str) and plain(continuation.group(1)):
            result[current] = (result[current] + ' ' + continuation.group(1)).strip()
            continue
        match = re.fullmatch(r'([a-z][a-z_-]*):(?: (\S(?:.*\S)?))?', line)
        if not match or match.group(1) in result:
            fail(f'{path}: invalid front matter')
            return {}
        current, value = match.groups()
        value = value or ''
        if value and not plain(value):
            fail(f'{path}: invalid scalar')
            return {}
        result[current] = [] if current == 'tools' and not value else value
    if not result:
        fail(f'{path}: empty front matter')
    return result


market = json_file('.claude-plugin/marketplace.json')
if market.get('name') != 'duolane':
    fail('marketplace: name must be duolane')
if not isinstance(market.get('owner'), dict) or not present(market['owner'].get('name')):
    fail('marketplace: owner.name is required')
plugins = market.get('plugins')
if not isinstance(plugins, list) or len(plugins) != 1 or not isinstance(plugins[0], dict) or plugins[0].get('name') != 'duolane' or plugins[0].get('source') != './plugin':
    fail('marketplace: expected one duolane plugin with source ./plugin')
manifest = json_file('plugin/.claude-plugin/plugin.json')
if manifest.get('name') != 'duolane':
    fail('plugin: name must be duolane')
if not present(manifest.get('description')):
    fail('plugin: description is required')
if not isinstance(manifest.get('author'), dict) or not present(manifest['author'].get('name')):
    fail('plugin: author.name is required')
crate_text = read('Cargo.toml')
try:
    version = tomllib.loads(crate_text or '')['package']['version']
    if not present(version):
        raise ValueError('empty version')
except (KeyError, TypeError, ValueError) as error:
    fail(f'Cargo.toml: invalid package version: {error}')
    version = None
if not present(manifest.get('version')) or manifest.get('version') != version:
    fail('plugin: version must equal Cargo.toml package version')
servers = json_file('plugin/.mcp.json').get('mcpServers')
if not isinstance(servers, dict) or set(servers) != {'agy'} or not isinstance(servers.get('agy'), dict) or not set(servers['agy']) <= {'command', 'args', 'type', 'env'} or servers['agy'].get('type', 'stdio') != 'stdio' or servers['agy'].get('command') != 'duolane' or servers['agy'].get('args') != ['agy', 'mcp']:
    fail('plugin: expected only agy server running duolane agy mcp')
elif servers['agy'].get('env') != SERVER_ENV:
    fail('plugin: agy server env must be exactly DUOLANE_AGY_TASK_HOOK=1')
if json.dumps(json_file('plugin/hooks/hooks.json'), sort_keys=True) != json.dumps(HOOKS, sort_keys=True):
    fail('plugin: hooks/hooks.json must be exactly the shipped hook')
frontmatter('plugin/skills/agy-review/SKILL.md')
agent = frontmatter('plugin/agents/agy-reviewer.md')
if agent.get('model') != 'sonnet':
    fail('agent: model must be sonnet')
tools = agent.get('tools', [])
if isinstance(tools, str):
    tools = [item.strip() for item in tools.split(',')]
if not isinstance(tools, list) or set(tools) != TOOLS or len(tools) != len(TOOLS):
    fail('agent: tools must match the required set')
adapter = read('src/agy/mcp.rs')
if adapter is not None:
    registry = re.search(r'const TOOLS:\s*&\[Tool\]\s*=\s*&\[(.*?)\];', adapter, re.S)
    names = set(re.findall(r'Tool\s*\{\s*name:\s*"(agy_[^"]+)"\s*,\s*op:\s*"[^"]+"\s*,[^}]*\bschema:\s*\w+', registry.group(1))) if registry else set()
    for name in sorted(SEND_TOOLS - names):
        fail(f'adapter: {name} is not an adapter tool')
    for tool in sorted(tool for tool in tools if isinstance(tool, str) and tool.startswith(PREFIX)):
        if tool[len(PREFIX):] not in names:
            fail(f'agent: {tool} is absent from adapter tools')
for error in errors:
    print(error)
if errors:
    sys.exit(1)
print('plugin check passed')
