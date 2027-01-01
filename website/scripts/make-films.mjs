// Films the examples in the pages: the script from the page, performed by the animated hands of a
// choreography, as `handos trace render` shows it.
//
//   npm run films                  every film that is missing or was made from something else
//   npm run films -- tap lasso     these, whether they need it or not
//   npm run films -- --check       only says which ones are missing or old
//
// films/NAME.json is a choreography like those in ../scenarios/, for the `:::example{film="NAME"}`
// in some page. Beside the choreography it may have a `film`:
//
//   shows     what can be seen but handOs does not report: [{ "t": 2, "say": "A note appears" }]
//   expect    what handOs has to do, in this order; other things may happen in between
//   script    the init.luau around an example that is only a fragment. It has to contain the lines
//             of the fragment
//   std       modules to copy from the standard library: { "modules/my_pointer.luau": "pointer" }
//   package   what the script is called in the log, "init" by default
//   settings  a handos.yaml
//   awake     start awake, for scripts without a gesture that wakes handOs
//   desktop   how high the desktop is in logical pixels, 600 by default
//
// Needs ffmpeg with libass, and ../target/debug/handos or $HANDOS.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, globSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { blocks, fingerprint } from '../src/markdown/snippets.mjs';

const site = join(import.meta.dirname, '..');
const handos = resolve(process.env.HANDOS ?? join(site, '../target/debug/handos'));
const [WIDTH, HEIGHT, FPS] = [1280, 720, 30];
// Part of the fingerprint of a film, so that all are made again when this program films differently.
const EDITION = 2;

function run(command, args, options = {}) {
	const done = spawnSync(command, args, { encoding: 'utf8', maxBuffer: 1 << 26, ...options });
	if (done.status !== 0) throw new Error(`${basename(command)} ${args[0]}: ${done.stderr || done.error}`);
	return done.stdout;
}

/** The examples of all pages, by film. */
function examples() {
	const root = join(site, 'src/content/docs');
	const all = new Map();
	for (const page of globSync('**/*.{md,mdx}', { cwd: root }).sort()) {
		for (const block of blocks(readFileSync(join(root, page), 'utf8'))) {
			if (block.language !== 'luau') continue;
			const where = `${page}:${block.line}`;
			if (!block.film) throw new Error(`${where}: this script is in no :::example`);
			const example = all.get(block.film) ?? { where, page, blocks: [] };
			if (example.page !== page) throw new Error(`${where}: ${example.page} has a film "${block.film}" too`);
			example.blocks.push(block);
			all.set(block.film, example);
		}
	}
	return all;
}

// --- What happened -----------------------------------------------------------------------------

const KEYS = {
	Control_L: 'Ctrl', Alt_L: 'Alt', Shift_L: 'Shift', Super_L: 'Super', Next: 'Page Down',
	Prior: 'Page Up', Return: 'Enter', space: 'Space', Tab: 'Tab',
};
const NOTES = ['C', 'C♯', 'D', 'E♭', 'E', 'F', 'F♯', 'G', 'A♭', 'A', 'B♭', 'B'];

function note(pitch) {
	const midi = Math.round(69 + 12 * Math.log2(pitch / 440));
	return `${NOTES[midi % 12]}${Math.floor(midi / 12) - 1}`;
}

/** Turns the list from `handos trace render` into sentences: { t, text, kind }. */
function told(lines, name, awake) {
	const out = [];
	const say = (t, kind, text) => out.push({ t, kind, text });
	let mode = awake ? 'default' : 'sleep';
	let chord = null;
	let click = null;
	for (const line of lines) {
		const { t, what } = line;
		if (what === 'script.error') throw new Error(`the script failed: ${line.message}\n${line.traceback ?? ''}`);
		if (what === 'mode.changed') {
			if (line.mode === 'sleep') say(t, 'mode', 'Falls asleep');
			else say(t, 'mode', mode === 'sleep' ? 'Wakes up' : `Enters the mode “${line.mode}”`);
			mode = line.mode;
		} else if (what === 'script.log') {
			say(t, 'log', { level: line.level, package: name, text: line.text });
		} else if (what === 'process.started') {
			say(t, 'flow', `Starts the flow “${line.name}”`);
		} else if (what === 'process.ended') {
			say(t, 'flow', `Ends the flow “${line.name}”: ${line.outcome}`);
		} else if (what === 'sound') {
			say(t, 'sound', line.pitch ? `Plays ${note(line.pitch)}` : 'Plays the recording');
		} else if (what === 'clipboard') {
			say(t, 'clipboard', 'Writes to the clipboard');
		} else if (what === 'key') {
			const key = KEYS[line.key] ?? line.key;
			if (line.pressed) {
				chord ??= { t, keys: [], down: 0, entry: null };
				chord.keys.push(key);
				chord.down += 1;
				chord.entry ??= out.push({ t, kind: 'key', text: '' }) - 1;
			} else if (chord) {
				chord.down -= 1;
				if (!chord.down) {
					const keys = chord.keys.join('+');
					const held = t - chord.t > 0.3;
					out[chord.entry].text = held ? `Holds ${keys} down` : `Presses ${keys}`;
					if (held) say(t, 'key', `Lets go of ${keys}`);
					chord = null;
				}
			}
		} else if (what === 'button') {
			if (line.pressed) click = { t, at: line.at, entry: out.push({ t, kind: 'click', text: '' }) - 1 };
			else if (click) {
				const far = click.at && line.at && Math.hypot(click.at[0] - line.at[0], click.at[1] - line.at[1]);
				out[click.entry].text = far > 0.02 ? `Drags with the ${line.button} button` : `Clicks the ${line.button} button`;
				click = null;
			}
		} else if (what === 'scroll') {
			const last = out.at(-1);
			const text = line.by[1] > 0 ? 'Scrolls down' : 'Scrolls up';
			if (last?.kind === 'scroll' && last.text === text) continue;
			say(t, 'scroll', text);
		}
	}
	if (chord || click) throw new Error('a key or a button is still down when the film ends');
	return out;
}

const spoken = ({ kind, text }) => (kind === 'log' ? `Logs: ${text.text}` : text);

// --- Pictures of what cannot be seen -----------------------------------------------------------

/**
 * Subtitles in which keys, clicks and sounds show for a moment, and log lines as in a terminal. That
 * is large where there are no hands to look at.
 */
function subtitles(events, seconds, hands) {
	const time = (t) => {
		const c = Math.round(Math.min(t, seconds) * 100);
		const two = (n) => String(n).padStart(2, '0');
		return `${Math.floor(c / 360000)}:${two(Math.floor(c / 6000) % 60)}:${two(Math.floor(c / 100) % 60)}.${two(c % 100)}`;
	};
	const safe = (text) => text.replaceAll('\\', '\\\\').replaceAll('{', '(').replaceAll('}', ')').replaceAll('\n', ' ');
	const lines = [];
	const add = (from, to, style, text) => lines.push(`Dialogue: 0,${time(from)},${time(to)},${style},,0,0,0,,${text}`);
	const logs = events.filter((event) => event.kind === 'log');
	logs.forEach((log, i) => {
		const shown = logs.slice(Math.max(0, i - 3), i + 1).map(({ text: { level, package: name, text } }) => {
			const line = `${level.padEnd(5)} ${name}: ${text}`;
			return safe(line.length > 62 ? `${line.slice(0, 61)}…` : line).replaceAll('  ', '\\h ');
		});
		const prompt = '{\\c&HFFE0A9&}$ handos logs -f{\\c&HF0F0F0&}';
		add(log.t, logs[i + 1]?.t ?? seconds, 'Log', [prompt, ...shown].join('\\N'));
	});
	const acts = events.filter((event) => ['key', 'click', 'scroll', 'sound'].includes(event.kind));
	acts.forEach((act, i) => {
		const held = act.text.startsWith('Holds');
		const next = acts[i + 1]?.t ?? seconds;
		const text = act.text.replace(/^(Presses|Holds|Lets go of) /, '');
		const label = { Presses: text, Holds: text, Lets: `${text} released` }[act.text.split(' ')[0]] ?? (act.kind === 'sound' ? act.text.replace('Plays', '♪') : act.text);
		add(act.t, held ? next : Math.min(next, act.t + 1.6), 'Act', safe(label));
	});
	// Border style 4 is one box around all lines, as wide as "shadow" beyond them.
	const style = (name, font, size, colour, back, align, room) =>
		`Style: ${name},${font},${size},${colour},${colour},${back},${back},${name === 'Act' ? 1 : 0},0,0,0,100,100,0,0,4,0,${room},${align},44,44,42,1`;
	return `[Script Info]
ScriptType: v4.00+
PlayResX: ${WIDTH}
PlayResY: ${HEIGHT}
WrapStyle: 2

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
${style('Log', 'Noto Sans Mono', hands ? 30 : 42, '&H00F0F0F0', '&H00332A22', hands ? 1 : 5, 16)}
${style('Act', 'Noto Sans', 46, '&H00181008', '&H00FFE0A9', 3, 14)}

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
${lines.join('\n')}
`;
}

// --- Filming -----------------------------------------------------------------------------------

function script(example, film) {
	const files = {};
	let entry = film.script && readFileSync(join(site, 'films', film.script), 'utf8');
	for (const block of example.blocks) {
		if (block.meta.includes('fragment')) {
			const squeezed = (text) => text.replace(/\s+/g, ' ').trim();
			if (!entry || !squeezed(entry).includes(squeezed(block.code))) {
				throw new Error(`${example.where}: "film.script" has to contain the fragment`);
			}
		} else if (block.title.startsWith('modules/')) files[block.title] = block.code;
		else if (entry) throw new Error(`${example.where}: more than one entry script`);
		else entry = block.code;
	}
	files['init.luau'] = entry;
	for (const [file, name] of Object.entries(film.std ?? {})) files[file] = run(handos, ['api', '--std', name]);
	return files;
}

/** What a film depends on beside the code in the page. */
function recipe(name) {
	const text = readFileSync(join(site, 'films', `${name}.json`), 'utf8');
	const extra = JSON.parse(text).film?.script;
	const all = text + (extra ? readFileSync(join(site, 'films', extra), 'utf8') : '') + EDITION;
	return createHash('sha256').update(all).digest('hex').slice(0, 16);
}

function make(name, example) {
	const { film = {}, ...scene } = JSON.parse(readFileSync(join(site, 'films', `${name}.json`), 'utf8'));
	const dir = mkdtempSync(join(tmpdir(), 'handos-film-'));
	try {
		const write = (file, text) => {
			mkdirSync(dirname(join(dir, file)), { recursive: true });
			writeFileSync(join(dir, file), text);
			return join(dir, file);
		};
		for (const [file, text] of Object.entries(script(example, film))) write(`script/${file}`, text);
		const settings = write('handos.yaml', film.settings ?? '');
		const raw = join(dir, 'raw.mp4');
		const list = join(dir, 'events.jsonl');
		const env = { ...process.env, XDG_STATE_HOME: join(dir, 'state'), XDG_DATA_HOME: join(dir, 'data') };
		run(handos, [
			'--config', settings, 'trace', 'render', write('scene.json', JSON.stringify(scene)),
			'--script', join(dir, 'script'), '--out', raw, '--events', list,
			'--size', `${WIDTH}x${HEIGHT}`, '--desktop', String(film.desktop ?? 600), '--fps', String(FPS), ...(film.awake ? ['--awake'] : []),
		], { env });
		const happened = readFileSync(list, 'utf8').split('\n').filter(Boolean).map((line) => JSON.parse(line));
		const events = told(happened, film.package ?? 'init', film.awake);
		let from = 0;
		for (const text of film.expect ?? []) {
			const at = events.findIndex((event, i) => i >= from && spoken(event) === text);
			if (at < 0) {
				throw new Error(`"${text}" did not happen; this did:\n${events.map((e) => `  ${e.t.toFixed(2)}  ${spoken(e)}`).join('\n')}`);
			}
			from = at + 1;
		}
		const probe = JSON.parse(run('ffprobe', ['-v', 'error', '-show_format', '-of', 'json', raw]));
		const seconds = Number(probe.format.duration);
		const sound = events.some((event) => event.kind === 'sound');
		const out = join(site, 'public/films', `${name}.mp4`);
		mkdirSync(dirname(out), { recursive: true });
		write('acts.ass', subtitles(events, seconds, scene.steps.length > 1));
		run('ffmpeg', [
			'-v', 'error', '-y', '-i', raw, '-vf', 'ass=acts.ass', '-c:v', 'libx264', '-preset', 'slow', '-crf', '25',
			'-pix_fmt', 'yuv420p', ...(sound ? ['-c:a', 'aac', '-b:a', '96k'] : ['-an']), '-movflags', '+faststart', out,
		], { cwd: dir });
		const moments = [
			...scene.steps.map(({ t, say }) => ({ t, who: 'you', text: say })),
			...events.map((event) => ({ t: event.t, who: 'handos', text: spoken(event) })),
			...(film.shows ?? []).map(({ t, say }) => ({ t, who: 'handos', text: say })),
		].map((moment) => ({ ...moment, t: Math.round(moment.t * 100) / 100 })).sort((a, b) => a.t - b.t);
		// The picture before it plays shows the script at work, not an empty screen.
		const poster = film.poster ?? Math.min(seconds - 0.2, (moments.filter((m) => m.who === 'handos' && m.text !== 'Wakes up')[0]?.t ?? 1) + 0.5);
		run('ffmpeg', ['-v', 'error', '-y', '-ss', String(poster), '-i', out, '-frames:v', '1', '-q:v', '4', out.replace('.mp4', '.jpg')]);
		const about = { title: scene.title, of: fingerprint(example.blocks.map((b) => b.code)), recipe: recipe(name), sound, events: moments };
		mkdirSync(join(site, 'src/films'), { recursive: true });
		writeFileSync(join(site, 'src/films', `${name}.json`), `${JSON.stringify(about, null, '\t')}\n`);
		console.log(`${name}: ${seconds.toFixed(1)} s, ${Math.round(statSync(out).size / 1024)} KiB`);
		for (const { t, who, text } of moments) console.log(`  ${t.toFixed(2).padStart(6)}  ${who === 'you' ? 'you     ' : '  handOs'}  ${text}`);
	} finally {
		rmSync(dir, { recursive: true, force: true });
	}
}

const args = process.argv.slice(2);
const only = args.filter((arg) => !arg.startsWith('--'));
const all = examples();
let bad = 0;
const complain = (text) => {
	bad += 1;
	console.error(text);
};
for (const name of globSync('*.json', { cwd: join(site, 'films') }).map((file) => basename(file, '.json'))) {
	if (!all.has(name)) complain(`films/${name}.json: no page has this film`);
}
for (const name of only) if (!all.has(name)) complain(`${name}: no page has this film`);
for (const [name, example] of all) {
	if (only.length && !only.includes(name)) continue;
	if (!existsSync(join(site, 'films', `${name}.json`))) {
		complain(`${example.where}: films/${name}.json is missing`);
		continue;
	}
	const about = join(site, 'src/films', `${name}.json`);
	const made = existsSync(about) && existsSync(join(site, 'public/films', `${name}.mp4`)) && JSON.parse(readFileSync(about, 'utf8'));
	const fresh = made && made.of === fingerprint(example.blocks.map((b) => b.code)) && made.recipe === recipe(name);
	if (fresh && !only.length) continue;
	if (args.includes('--check')) {
		complain(`${name}: ${made ? 'the film is old' : 'there is no film'}`);
		continue;
	}
	try {
		make(name, example);
	} catch (error) {
		complain(`${name} (${example.where}): ${error.message}`);
	}
}
process.exit(bad ? 1 : 0);
