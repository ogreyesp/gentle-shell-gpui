// The extension that keeps a skill turned off out of the prompt, with a stand-in
// for Pi and gentle-pi: `node --test crates/app/src/features/project/skills_off/tests/gentle-skills.test.mjs`
// (Node 22.18 or newer, which reads TypeScript).
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join } from 'node:path';
import { after, test } from 'node:test';

// Pi: its settings here are the paths they turn off.
const root = mkdtempSync(join(tmpdir(), 'gentle-skills-'));
after(() => rmSync(root, { recursive: true, force: true }));
globalThis.fakePi = {
  CONFIG_DIR_NAME: '.pi',
  getAgentDir: () => join(root, 'agent'),
  SettingsManager: {
    fromStorage(storage, { projectTrusted }) {
      const errors = [];
      const off = (projectTrusted ? ['global', 'project'] : ['global']).flatMap((scope) => {
        let text;
        storage.withLock(scope, (current) => { text = current; });
        try { return text ? JSON.parse(text) : []; } catch (error) { errors.push({ scope, error }); return []; }
      });
      return { off, drainErrors: () => errors };
    },
  },
  DefaultPackageManager: class {
    constructor({ settingsManager }) { this.off = settingsManager.off; }
    async resolve() { return { skills: [...this.off.map((path) => ({ path, enabled: false })), { path: '/on/stays/SKILL.md', enabled: true }] }; }
  },
  loadSkills: ({ skillPaths }) => ({ skills: skillPaths.map((path) => ({ name: basename(dirname(path)) })) }),
};
const stub = `data:text/javascript,${encodeURIComponent(`const pi = globalThis.fakePi; ${Object.keys(globalThis.fakePi).map((name) => `export const ${name} = pi.${name};`).join('')}`)}`;
registerHooks({ resolve: (name, context, next) => (name === '@earendil-works/pi-coding-agent' ? { url: stub, shortCircuit: true } : next(name, context)) });
const { default: gentleSkills } = await import('../gentle-skills.ts');

const HEAD = '<!-- gentle-pi effective skills begin -->\n## Effective session skills: on disk\n| Skill | Trigger / description | Path |\n| --- | --- | --- |';
const row = (name, path = `/copies/${name}/SKILL.md`) => `| \`${name}\` | What ${name} does \\| when | \`${path}\` |`;
const block = (...rows) => [HEAD, ...rows, '<!-- gentle-pi effective skills end -->'].join('\n');
const append = (options, text) => { options.appendSystemPrompt = options.appendSystemPrompt ? `${options.appendSystemPrompt}\n\n${text}` : text; };
const list = (...names) => `<skills>\n<available_skills>\n${names.map((name) => `  <skill>\n    <name>${name}</name>\n    <description>What ${name} does</description>\n    <location>/on/${name}/SKILL.md</location>\n  </skill>\n`).join('')}</available_skills>\n</skills>`;

let made = 0;
/** An agent in a folder whose settings hold `off` (a string is written as it is). */
function agent(off, { trusted = true, loaded = ['/on/stays/SKILL.md'] } = {}) {
  const cwd = join(root, `work-${made++}`);
  mkdirSync(join(cwd, '.pi'), { recursive: true });
  writeFileSync(join(cwd, '.pi/settings.json'), typeof off === 'string' ? off : JSON.stringify(off));
  const on = {};
  const told = [];
  gentleSkills({ on: (name, run) => { on[name] = run; } });
  const ctx = { cwd, isProjectTrusted: () => trusted, hasUI: true, ui: { notify: (text) => told.push(text) } };
  on.session_start({}, ctx);
  return {
    told,
    /** A turn's appended prompt, with gentle-pi's `table` written before or after ours runs. */
    async turn(table, { first = false, mine = 'Mine' } = {}) {
      const options = { appendSystemPrompt: mine, skills: loaded.map((filePath) => ({ filePath })) };
      if (first) append(options, table);
      await on.before_agent_start({ systemPromptOptions: options }, ctx);
      if (!first) append(options, table);
      append(options, 'Last');
      return { ...options }.appendSystemPrompt;
    },
    request: (messages) => on.context_with_system({ messages }, ctx)?.messages ?? messages,
  };
}
const OFF = ['/on/gone/SKILL.md'];

test('its row goes whichever runs first, and every turn is the same', async () => {
  const pi = agent(OFF);
  const want = `Mine\n\n${block(row('loose'))}\n\nLast`;
  for (const first of [false, true, false]) assert.equal(await pi.turn(block(row('gone'), row('loose')), { first }), want);
  assert.deepEqual(pi.told, []);
});

test('its row goes too when nothing was appended before', async () => {
  for (const mine of [null, '']) {
    const pi = agent(OFF);
    const turn = () => pi.turn(block(row('gone'), row('loose')), { mine });
    for (let again = 0; again < 2; again++) assert.equal(await turn(), `${block(row('loose'))}\n\nLast`);
    assert.deepEqual(pi.told, []);
    const saved = [{ role: 'system', content: '', sections: { addendum: block(row('gone'), row('loose')) } }];
    assert.equal(pi.request(saved)[0].sections.addendum, block(row('loose')));
  }
});

test('with no row left there is no table', async () => {
  for (const first of [false, true]) assert.equal(await agent(OFF).turn(block(row('gone')), { first }), 'Mine\n\nLast');
});

test('a row this can not read keeps the table', async () => {
  const odd = '| `odd` | another shape |';
  assert.equal(await agent(OFF).turn(block(row('gone'), odd)), `Mine\n\n${block(odd)}\n\nLast`);
});

test('a copy with its name that Pi loads stays', async () => {
  const pi = agent(OFF, { loaded: ['/other/gone/SKILL.md'] });
  const table = block(row('gone', '/other/gone/SKILL.md'));
  assert.equal(await pi.turn(table), `Mine\n\n${table}\n\nLast`);
});

test('nothing off, or off in a folder that is not trusted, changes nothing', async () => {
  const table = block(row('gone'));
  for (const pi of [agent([]), agent(OFF, { trusted: false })]) {
    assert.equal(await pi.turn(table), `Mine\n\n${table}\n\nLast`);
    const saved = [{ role: 'system', content: '', sections: { addendum: table } }];
    assert.equal(pi.request(saved), saved);
  }
});

test('settings it can not read leave the prompt, told once and without their text', async () => {
  const pi = agent('["a-secret", ');
  const table = block(row('gone'));
  for (let turn = 0; turn < 2; turn++) assert.equal(await pi.turn(table), `Mine\n\n${table}\n\nLast`);
  assert.equal(pi.told.length, 1);
  assert.doesNotMatch(pi.told[0], /a-secret/);
});

test('a Pi that changed leaves the prompt, told once', async () => {
  const manager = globalThis.fakePi.DefaultPackageManager.prototype;
  const { resolve } = manager;
  manager.resolve = async () => ({});
  try {
    const pi = agent(OFF);
    const table = block(row('gone'));
    for (let turn = 0; turn < 2; turn++) assert.equal(await pi.turn(table), `Mine\n\n${table}\n\nLast`);
    assert.equal(pi.told.length, 1);
  } finally {
    manager.resolve = resolve;
  }
});

test('a conversation saved while it was on stops saying it, and says nothing twice', async () => {
  const pi = agent(OFF);
  const now = await pi.turn(block(row('gone')));
  const user = { role: 'user', content: 'Tell me of `gone`' };
  const tools = [{ name: 'read' }];
  const saved = [
    { role: 'system', content: '', sections: { rules: 'R', addendum: `Mine\n\n${block(row('gone'))}\n\nLast`, skills: list('gone', 'stays') }, toolsAdded: tools },
    user,
    { role: 'system', content: '', sections: { skills: list('stays'), addendum: now } },
    user,
    { role: 'system', content: '', sections: { addendum: now }, toolsRemoved: tools },
  ];
  const kept = structuredClone(saved);
  const sent = pi.request(saved);
  assert.deepEqual(sent, [
    { role: 'system', content: '', sections: { rules: 'R', addendum: now, skills: list('stays') }, toolsAdded: tools },
    user,
    user,
    { role: 'system', content: '', sections: {}, toolsRemoved: tools },
  ]);
  assert.deepEqual(saved, kept);
  assert.deepEqual(pi.request(saved), sent);
});

test('the only skill Pi listed, once off, leaves no list', async () => {
  const pi = agent(OFF, { loaded: [] });
  await pi.turn(block(row('gone')));
  const [head] = pi.request([{ role: 'system', content: '', sections: { rules: 'R', skills: list('gone') } }]);
  assert.deepEqual(head.sections, { rules: 'R' });
});
