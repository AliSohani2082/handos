export default {
	height: 268,
	label: 'Modes are a stack. The base mode is default and holds the pointer. A pushed mode, here drawing, lies above it. Both are live, and the upper one wins when both want the same hand. Bindings of the mode any are live beside them all. In sleep only the bindings of sleep are live.',
	texts: [
		{ at: [10, 18], text: 'Awake', kind: 'title' },
		{ at: [276, 18], text: 'Asleep', kind: 'title' },
		{ at: [10, 226], text: 'Both are live. If they want the' },
		{ at: [10, 243], text: 'same hand, the upper one wins.' },
		{ at: [276, 226], text: 'Nothing else' },
		{ at: [276, 243], text: 'is live.' },
	],
	boxes: [
		{ at: [10, 42, 150, 66], title: 'drawing', lines: ['pushed on top'], kind: 'script' },
		{ at: [10, 132, 150, 66], title: 'default', lines: ['the base:', 'the pointer'], kind: 'script' },
		{ at: [172, 42, 74, 156], title: 'any', lines: ['always,', 'while', 'awake'], kind: 'script' },
		{ at: [276, 132, 114, 66], title: 'sleep', lines: ['an open palm', 'wakes'], kind: 'script' },
	],
	arrows: [{ path: [[85, 130], [85, 110]] }],
};
