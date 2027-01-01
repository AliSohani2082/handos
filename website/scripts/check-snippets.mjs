// Runs `handos check` on the examples in the pages, so that they are known to load.
//
//   npm run check-snippets                  all pages
//   npm run check-snippets -- canvas flows  pages whose path contains one of these
//
// ```luau                                 a whole script: checked
// ```luau title="modules/name.luau"       a module every script on the page can require
// ```luau fragment                        not a whole script: not checked
// ```yaml title="handos.yaml"             settings: checked with an empty script
//
// The program is ../target/debug/handos, or $HANDOS. With luau-lsp on the PATH the types are
// checked too, which also finds mistakes inside handlers.
import { spawnSync } from 'node:child_process';
import { existsSync, globSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';

const here = import.meta.dirname;
const handos = resolve(process.env.HANDOS ?? join(here, '../../target/debug/handos'));
if (!existsSync(handos)) {
	console.error(`${handos} is missing: run \`cargo build -p handos\`, or set HANDOS.`);
	process.exit(2);
}

const wanted = process.argv.slice(2);
const root = join(here, '../src/content/docs');
const pages = globSync('**/*.{md,mdx}', { cwd: root })
	.filter((page) => !wanted.length || wanted.some((part) => page.includes(part)))
	.sort();
if (!pages.length) {
	console.error('No such page.');
	process.exit(2);
}

/** The fenced blocks of a page. Blocks may be indented, as in lists, steps and tabs. */
function blocks(text) {
	const found = [];
	let open = null;
	text.split('\n').forEach((line, i) => {
		const fence = line.match(/^(\s*)(`{3,})(.*)$/);
		if (open && fence && fence[2].length >= open.fence && !fence[3].trim()) {
			found.push({ ...open, code: open.lines.join('\n') + '\n' });
			open = null;
		} else if (open) {
			open.lines.push(line.startsWith(open.indent) ? line.slice(open.indent.length) : line.trimStart());
		} else if (fence) {
			const [language, ...meta] = fence[3].trim().split(/\s+/);
			open = {
				language,
				meta,
				title: fence[3].match(/title="([^"]*)"/)?.[1] ?? '',
				line: i + 1,
				indent: fence[1],
				fence: fence[2].length,
				lines: [],
			};
		}
	});
	if (open) throw new Error(`a code block that begins in line ${open.line} does not end`);
	return found;
}

let checked = 0;
let failed = 0;
for (const page of pages) {
	const all = blocks(readFileSync(join(root, page), 'utf8'));
	const luau = all.filter((b) => b.language === 'luau' && !b.meta.includes('fragment'));
	const modules = luau.filter((b) => b.title.startsWith('modules/'));
	const jobs = [
		...luau.filter((b) => !modules.includes(b)),
		...all.filter((b) => b.language === 'yaml' && b.title.endsWith('handos.yaml')),
	];
	for (const job of jobs) {
		const dir = mkdtempSync(join(tmpdir(), 'handos-docs-'));
		const write = (name, text) => {
			mkdirSync(dirname(join(dir, name)), { recursive: true });
			writeFileSync(join(dir, name), text);
		};
		try {
			const script = job.language === 'luau';
			write('handos.yaml', script ? '' : job.code);
			write('init.luau', script ? job.code : '--!strict\n');
			write('.luaurc', '{ "languageMode": "strict" }'); // as `handos init` does
			for (const module of modules) write(module.title, module.code);
			const run = spawnSync(handos, ['--config', join(dir, 'handos.yaml'), 'check'], {
				encoding: 'utf8',
				env: { ...process.env, XDG_STATE_HOME: join(dir, 'state'), XDG_DATA_HOME: join(dir, 'data') },
			});
			checked += 1;
			if (run.status !== 0) {
				failed += 1;
				const said = `${run.stdout}${run.stderr}`.trim().replaceAll(`${dir}/`, '').replace(/^/gm, '    ');
				console.error(`${page}:${job.line}  (line 1 of the example is line ${job.line + 1})\n${said}\n`);
			}
		} finally {
			rmSync(dir, { recursive: true, force: true });
		}
	}
}
const typed = spawnSync('luau-lsp', ['--version']).status === 0;
console.log(`${checked} examples checked, ${failed} failed${typed ? '' : ' (without types: luau-lsp is not on the PATH)'}`);
process.exit(failed ? 1 : 0);
