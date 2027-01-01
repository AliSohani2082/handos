export default {
	height: 420,
	label: 'For every camera frame the host moves the hands, everything attached to them and the pointer, and checks the triggers. When a trigger fires, the host sends an event to the script and goes on with the next frame. The script runs a handler, and its commands go back to the host, which carries them out and draws.',
	texts: [
		{ at: [95, 20], text: 'Host', anchor: 'middle', kind: 'title' },
		{ at: [312, 20], text: 'Scripts', anchor: 'middle', kind: 'title' },
	],
	boxes: [
		{ at: [10, 34, 170, 44], lines: ['the hand points of', 'a camera frame arrive'] },
		{ at: [10, 106, 170, 60], lines: ['hands, attached items', 'and the pointer move'] },
		{ at: [10, 194, 170, 44], lines: ['triggers are checked'] },
		{ at: [240, 194, 150, 44], lines: ['your handler runs'], kind: 'script' },
		{ at: [10, 290, 170, 44], lines: ['commands are', 'carried out'] },
		{ at: [10, 362, 170, 44], lines: ['the overlay is drawn'] },
	],
	arrows: [
		{ path: [[95, 80], [95, 104]] },
		{ path: [[95, 168], [95, 192]] },
		{ path: [[182, 216], [238, 216]], label: 'event', at: [210, 208], anchor: 'middle' },
		{ path: [[315, 240], [315, 312], [182, 312]], label: 'commands', at: [225, 304] },
		{ path: [[95, 240], [95, 288]], label: 'never waits', at: [105, 268] },
		{ path: [[95, 336], [95, 360]] },
	],
};
