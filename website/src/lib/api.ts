// The scripting API, cut into parts for reference/api.mdx. The text is runtime/types/handos.d.luau,
// which `handos api --types` prints and the tests compare with the running API.
import definitions from '../../../runtime/types/handos.d.luau?raw';

const lines = definitions.split('\n');
const start = lines.findIndex((line) => line.startsWith('declare handos: {'));
const end = lines.indexOf('}', start);
if (start < 0 || end < 0) throw new Error('handos.d.luau: no `declare handos: { … }`');

export const parts = new Map<string, string>();

function add(name: string, text: string[]) {
	if (parts.has(name)) throw new Error(`handos.d.luau: two parts are called "${name}"`);
	parts.set(name, text.join('\n').trim());
}

// `h.gesture`, `h.on` and the others: the members of `declare handos`, each with the comment above it.
let comment: string[] = [];
for (let i = start + 1; i < end; i++) {
	const line = lines[i];
	const member = line.match(/^\t([a-z_]+): /);
	if (!member) {
		comment = line.trim() ? [...comment, line] : [];
		continue;
	}
	let last = i;
	// A member that spans lines goes on until something else begins at the same depth.
	while (last + 1 < end && !/^\t(--|[a-z_]+: )/.test(lines[last + 1]) && lines[last + 1].trim()) last++;
	add(
		`h.${member[1]}`,
		[...comment, ...lines.slice(i, last + 1)].map((text) => text.replace(/^\t/, '')),
	);
	comment = [];
	i = last;
}

// The types: a comment that stands alone, such as `-- The canvas.`, begins a part.
let name = '';
let text: string[] = [];
for (let i = end + 1; i < lines.length; i++) {
	const title = lines[i].match(/^-- (.+)\.$/);
	if (title && !lines[i - 1].trim() && !lines[i + 1]?.trim()) {
		if (name) add(name, text);
		name = title[1];
		text = [];
	} else {
		text.push(lines[i]);
	}
}
if (name) add(name, text);

export function part(wanted: string): string {
	const found = parts.get(wanted);
	if (!found) throw new Error(`handos.d.luau has no "${wanted}"; it has ${[...parts.keys()].join(', ')}`);
	return found;
}
