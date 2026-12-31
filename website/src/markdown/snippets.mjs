// What the pages, the film maker and the snippet checker agree on about code blocks.
import { createHash } from 'node:crypto';

/** What a film was made from. It changes with the code, so that an old film is found out. */
export function fingerprint(codes) {
	const text = codes.map((code) => code.trim()).join('\n--\n');
	return createHash('sha256').update(text).digest('hex').slice(0, 16);
}

/**
 * The fenced blocks of a page, with the film of the `:::example` around each. Blocks may be
 * indented, as in lists, steps and tabs.
 */
export function blocks(text) {
	const found = [];
	let open = null;
	let example = null;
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
				film: example,
				lines: [],
			};
		} else if (/^\s*:{3,}example\b/.test(line)) {
			example = line.match(/film="([^"]*)"/)?.[1] ?? null;
		} else if (/^\s*:{3,}\s*$/.test(line)) {
			example = null;
		}
	});
	if (open) throw new Error(`a code block that begins in line ${open.line} does not end`);
	return found;
}
