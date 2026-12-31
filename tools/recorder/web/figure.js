// Where the hands of a choreography are at any moment, from the JSON files in `scenarios/`.
//
// A port of crates/handos-host/src/scenario.rs and crates/handos-hands/src/synth.rs, which say what
// the numbers mean. crates/handos-host/tests/recorder.rs checks that both agree.

/** Width over height of the camera picture. */
export const ASPECT = 4 / 3;

const PALM = [0, 1, 5, 9, 13, 17];
const PALM_TEMPLATE = [
	[0, 0, 0],
	[0.419, 0.366, -0.266],
	[0.342, 1.513, -0.052],
	[0, 1.523, 0],
	[-0.314, 1.409, -0.002],
	[-0.608, 1.205, -0.041],
];
const FINGERS = [
	[[0.62, 0.62, -0.28], [0.64, 0.53, 0.44]],
	[[0.1, 1, -0.04], [0.62, 0.38, 0.32]],
	[[0, 1, -0.04], [0.68, 0.43, 0.34]],
	[[-0.09, 1, -0.04], [0.63, 0.4, 0.33]],
	[[-0.2, 1, -0.04], [0.49, 0.29, 0.29]],
];
const [INDEX, MIDDLE, RING] = [1, 2, 3];
const CURLED = [1.45, 1.75, 1];
const pinching = (finger) => (finger === INDEX ? [1.08, 0.55, 0.4] : [1.2, 0.75, 0.5]);

const POSES = {
	open: { curl: [0, 0, 0, 0, 0] },
	fist: { curl: [0, 1, 1, 1, 1], thumbOn: MIDDLE },
	point: { curl: [0, 0, 1, 1, 1], thumbOn: MIDDLE },
	flick: { curl: [0, 0.45, 1, 1, 1], thumbOn: MIDDLE },
	peace: { curl: [0, 0, 0, 1, 1], thumbOn: RING },
	thumb_up: { curl: [0, 1, 1, 1, 1] },
	ready: { curl: [0, 0, 0.25, 0.35, 0.4], pinch: [INDEX, 0.9] },
	pinch: { curl: [0, 0, 0.25, 0.35, 0.4], pinch: [INDEX, 0.08] },
	ready_middle: { curl: [0, 0.1, 0, 0.3, 0.4], pinch: [MIDDLE, 0.9] },
	pinch_middle: { curl: [0, 0.1, 0, 0.3, 0.4], pinch: [MIDDLE, 0.08] },
	ready_ring: { curl: [0, 0, 0.1, 0, 0.3], pinch: [RING, 0.9] },
	pinch_ring: { curl: [0, 0, 0.1, 0, 0.3], pinch: [RING, 0.08] },
};
/** A pinch does not move the point the hand aims with, except with the ring finger. */
const RELAXED = { pinch: "ready", pinch_middle: "ready_middle" };
const HAND_SCALE = 0.6;
const BOX = [[0.15, 0.15], [0.85, 0.85]];

const axes = (f) => [f(0), f(1), f(2)];
const tipOf = (finger) => 4 + finger * 4;
const distance = (a, b) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
const unit = (v) => {
	const n = Math.max(Math.hypot(...v), 1e-6);
	return axes((k) => v[k] / n);
};
const towards = (from, to, length) => {
	const d = unit(axes((k) => to[k] - from[k]));
	return axes((k) => from[k] + d[k] * length);
};

function bend(p, finger, bends) {
	const [[x, y, z], bones] = FINGERS[finger];
	const along = Math.hypot(x, y);
	let angle = Math.atan2(-z, along);
	for (let i = 0; i < 3; i++) {
		angle += bends[i];
		const flat = Math.cos(angle) / along;
		const direction = [x * flat, y * flat, -Math.sin(angle)];
		const joint = tipOf(finger) - 3 + i;
		p[joint + 1] = axes((k) => p[joint][k] + direction[k] * bones[i]);
	}
}

function reach(p, chain, target) {
	const bones = [0, 1, 2].map((i) => distance(p[chain[i]], p[chain[i + 1]]));
	const root = p[chain[0]];
	const q = chain.map((i) => p[i]);
	for (let round = 0; round < 40; round++) {
		q[3] = target;
		for (let i = 2; i >= 0; i--) q[i] = towards(q[i + 1], q[i], bones[i]);
		q[0] = root;
		for (let i = 0; i < 3; i++) q[i + 1] = towards(q[i], q[i + 1], bones[i]);
	}
	chain.forEach((joint, i) => (p[joint] = q[i]));
}

function shape({ curl, pinch, thumbOn }) {
	const p = [];
	PALM.forEach((joint, i) => (p[joint] = PALM_TEMPLATE[i]));
	let direction = unit(FINGERS[0][0]);
	let at = p[1];
	[0.25, 0.7, 0.9].forEach((angle, i) => {
		const by = angle * curl[0];
		direction = unit([direction[0] - by, direction[1] + 0.2 * by, direction[2] - 0.1 * by]);
		at = axes((k) => at[k] + direction[k] * FINGERS[0][1][i]);
		p[2 + i] = at;
	});
	for (let finger = 1; finger < 5; finger++) bend(p, finger, CURLED.map((b) => b * curl[finger]));
	if (thumbOn) {
		const [a, b] = [p[tipOf(thumbOn) - 2], p[tipOf(thumbOn) - 1]];
		const on = axes((k) => (a[k] + b[k]) / 2);
		on[2] -= 0.1;
		reach(p, [1, 2, 3, 4], on);
	}
	if (pinch) {
		const [finger, gap] = pinch;
		const tip = tipOf(finger);
		bend(p, finger, pinching(finger));
		const meet = p[tip];
		const apart = unit(axes((k) => p[tip - 3][k] - p[1][k]));
		reach(p, [1, 2, 3, 4], axes((k) => meet[k] - (apart[k] * gap) / 2));
		reach(p, [tip - 3, tip - 2, tip - 1, tip], axes((k) => meet[k] + (apart[k] * gap) / 2));
	}
	return p;
}

const SHAPES = Object.fromEntries(Object.entries(POSES).map(([name, pose]) => [name, shape(pose)]));

/** The 21 landmarks in the mirrored picture: 0 to 1 across and down, depth on the scale of x. */
function image(pose, side, { at, size, roll, turn }) {
	const [turnSin, turnCos] = [Math.sin(turn), Math.cos(turn)];
	const [rollSin, rollCos] = [Math.sin(roll), Math.cos(roll)];
	const mirror = side === "left" ? -1 : 1;
	const turned = SHAPES[pose].map(([x0, y0, z0]) => {
		const [x1, z] = [x0 * turnCos + z0 * turnSin, z0 * turnCos - x0 * turnSin];
		const [x, y] = [-x1 * mirror, -y0];
		return [x * rollCos - y * rollSin, x * rollSin + y * rollCos, z];
	});
	const centre = axes((k) => [0, 5, 9, 13, 17].reduce((sum, i) => sum + turned[i][k], 0) / 5);
	return turned.map((p) => {
		const [x, y, z] = axes((k) => p[k] - centre[k]);
		return [at[0] + (x * size) / ASPECT, at[1] + y * size, (z * size) / ASPECT];
	});
}

/** The palm centre that brings the fingertip or the pinch of this pose to `tip`. */
function reaching(pose, side, hand, tip, other) {
	const centred = { ...hand, at: [0.5, 0.5] };
	const points = image(pose, side, centred);
	const finger = POSES[pose].pinch?.[0];
	const point = [0, 1].map((k) =>
		finger ? (points[4][k] + points[tipOf(finger)][k]) / 2 : points[8][k],
	);
	if (tip === "palm") return [0, 1].map((k) => 0.5 + other[k] - point[k]);
	const relaxed = image(RELAXED[pose] ?? pose, side, centred);
	const aim = [0, 1].map((k) => (relaxed[4][k] + relaxed[8][k] + relaxed[12][k]) / 3);
	const size = [(HAND_SCALE * ASPECT * 9) / 16, HAND_SCALE];
	return [0, 1].map((k) => {
		const aimed = tip[k] - (point[k] - aim[k]) * size[k];
		return 0.5 + BOX[0][k] + aimed * (BOX[1][k] - BOX[0][k]) - aim[k];
	});
}

const radians = (degrees) => (degrees * Math.PI) / 180;
const placed = ({ at, size, roll, turn }) => ({ at, size, roll: radians(roll), turn: radians(turn) });

function states(keys, side, other) {
	let last = { t: 0, at: [0.5, 0.5], pose: "open", roll: 0, turn: 0, size: 0.12, gone: false };
	return keys.map((key) => {
		const { tip, ...rest } = key;
		const next = { ...last, ...rest };
		if (tip) {
			const there = tip === "palm" ? moment(other, side === "left" ? "right" : "left", [], key.t) : null;
			next.at = reaching(next.pose, side, placed(next), tip, there?.at ?? last.at);
		}
		return (last = next);
	});
}

/** Between key `i` and the next: a smooth curve through all keys that never swings past one. */
function glide(keys, value, i, s) {
	if (i + 1 >= keys.length) return value(keys[i]);
	const span = (k) => keys[k + 1].t - keys[k].t;
	const slope = (k) => (span(k) > 0 ? (value(keys[k + 1]) - value(keys[k])) / span(k) : 0);
	const speed = (k) => {
		if (k === 0 || k + 1 === keys.length) return 0;
		const [before, after] = [slope(k - 1), slope(k)];
		if (before * after <= 0) return 0;
		const [a, b] = [span(k - 1) + 2 * span(k), 2 * span(k - 1) + span(k)];
		return (a + b) / (a / before + b / after);
	};
	const [r, h] = [1 - s, span(i)];
	return (
		(1 + 2 * s) * r * r * value(keys[i]) +
		s * r * r * h * speed(i) +
		s * s * (3 - 2 * s) * value(keys[i + 1]) -
		s * s * r * h * speed(i + 1)
	);
}

/** A hand between two keys, or null while it is not in the picture. */
function moment(keys, side, other, t) {
	const all = states(keys, side, other);
	const i = all.findLastIndex((state) => state.t <= t);
	if (i < 0 || all[i].gone) return null;
	const [a, b] = [all[i], all[Math.min(i + 1, all.length - 1)]];
	const s = b.t > a.t ? (t - a.t) / (b.t - a.t) : 0;
	const at = (value) => glide(all, value, i, s);
	return {
		at: [at((k) => k.at[0]), at((k) => k.at[1])],
		size: at((k) => k.size),
		roll: at((k) => k.roll),
		turn: at((k) => k.turn),
		poses: [a.pose, b.pose],
		blend: s * s * (3 - 2 * s),
	};
}

/**
 * The hands of `scenario` at `t` seconds: `{ left, right }`, each null or
 * `{ points, size, turn, at, pinch }`. `pinch` is `{ at, gap }` while a pose with one is held.
 */
export function hands(scenario, t) {
	const one = (side, keys = [], other = []) => {
		const now = moment(keys, side, other, t);
		if (!now) return null;
		const [from, to] = now.poses.map((pose) => image(pose, side, placed(now)));
		const points = from.map((p, i) => axes((k) => p[k] + (to[i][k] - p[k]) * now.blend));
		const finger = POSES[now.poses[now.blend < 0.5 ? 0 : 1]].pinch?.[0];
		const pinch = finger && {
			at: [0, 1].map((k) => (points[4][k] + points[tipOf(finger)][k]) / 2),
			gap: Math.hypot(
				(points[4][0] - points[tipOf(finger)][0]) * ASPECT,
				points[4][1] - points[tipOf(finger)][1],
				(points[4][2] - points[tipOf(finger)][2]) * ASPECT,
			) / now.size,
		};
		return { points, size: now.size, turn: now.turn, at: now.at, pinch };
	};
	return {
		left: one("left", scenario.left, scenario.right),
		right: one("right", scenario.right, scenario.left),
	};
}

/** Between two keys that are less than this apart, in seconds, a hand pinches, shakes or swipes. */
const QUICK = 0.21;

/** `scenario` for somebody who follows it at this speed. Only what has to be quick stays as it is. */
export function slowed(scenario, speed) {
	const quick = [scenario.left, scenario.right]
		.flatMap((keys = []) => keys.slice(1).map(({ t }, i) => [keys[i].t, t]))
		.filter(([from, to]) => to - from < QUICK)
		.sort(([a], [b]) => a - b);
	const later = (t) => {
		let [kept, end] = [0, 0];
		for (const [from, to] of quick) {
			kept += Math.max(Math.min(to, t) - Math.max(from, end), 0);
			end = Math.max(end, to);
		}
		return t + (t - kept) * (1 / speed - 1);
	};
	const moved = (all) => all?.map((each) => ({ ...each, t: later(each.t) }));
	const { left, right, steps } = scenario;
	return { ...scenario, left: moved(left), right: moved(right), steps: moved(steps) };
}

/** Until the last key or word. */
export function seconds(scenario) {
	const all = [...(scenario.left ?? []), ...(scenario.right ?? []), ...(scenario.steps ?? [])];
	return all.reduce((last, { t }) => Math.max(last, t), 0);
}
