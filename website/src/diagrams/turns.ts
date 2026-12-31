export default {
	height: 300,
	label: 'A flow is one function. It runs for a moment, waits, and runs on where it stopped: it draws a label, waits a second, changes the label, waits again, and shows a message. While it waits, other handlers run and the hands keep moving.',
	texts: [
		{ at: [10, 18], text: 'Your function', kind: 'title' },
		{ at: [222, 18], text: 'Meanwhile', kind: 'title' },
	],
	boxes: [
		{ at: [10, 30, 170, 36], lines: ['draws the label'], kind: 'script' },
		{ at: [10, 86, 170, 48], lines: ['p:sleep(1)'], kind: 'outside', mono: true },
		{ at: [10, 154, 170, 36], lines: ['changes it'], kind: 'script' },
		{ at: [10, 210, 170, 48], lines: ['p:sleep(1)'], kind: 'outside', mono: true },
		{ at: [222, 86, 168, 48], lines: ['other handlers run,', 'hands and items move'] },
		{ at: [222, 210, 168, 48], lines: ['other handlers run,', 'hands and items move'] },
	],
	arrows: [
		{ path: [[95, 68], [95, 84]] },
		{ path: [[95, 136], [95, 152]] },
		{ path: [[95, 192], [95, 208]] },
		{ path: [[95, 260], [95, 290]], label: 'and so on', at: [105, 282] },
	],
};
