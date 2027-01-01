export default {
	height: 246,
	label: 'Your script runs once and hands the signal of a fingertip to a label. From then on the host moves the label with the fingertip on every frame, and the script is not called.',
	texts: [
		{ at: [10, 18], text: 'Once', kind: 'title' },
		{ at: [10, 132], text: 'On every frame', kind: 'title' },
	],
	boxes: [
		{ at: [10, 30, 130, 52], title: 'Your script', kind: 'script' },
		{ at: [260, 30, 130, 52], title: 'Label', lines: ['at = the fingertip'] },
		{ at: [10, 144, 110, 52], title: 'Hand', lines: ['has moved'] },
		{ at: [145, 144, 110, 52], title: 'Signal', lines: ['its fingertip'] },
		{ at: [280, 144, 110, 52], title: 'Label', lines: ['moves along'] },
	],
	arrows: [
		{ path: [[142, 56], [258, 56]], label: 'makes', at: [200, 48], anchor: 'middle' },
		{ path: [[122, 170], [143, 170]] },
		{ path: [[257, 170], [278, 170]] },
		{ path: [[335, 198], [335, 230], [65, 230], [65, 198]], label: 'next frame, without your script', at: [200, 222], anchor: 'middle' },
	],
};
