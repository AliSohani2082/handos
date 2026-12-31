// Draws the person who shows what to do: a faint body with arms, and two clear hands.
import { ASPECT } from "./figure.js";

const HAND = {
	left: { front: "#45e0cb", back: "#1f9384", edge: "#06302b" },
	right: { front: "#ffbf69", back: "#c07a22", edge: "#3d2405" },
};
const FINGER_WIDTH = [0.3, 0.27, 0.27, 0.25, 0.21];
const PALM_EDGE = [1, 5, 9, 13, 17];

/** Two layers, so that overlapping parts do not add up to darker spots. */
const layers = [0, 1].map(() => document.createElement("canvas"));

function layer(which, target) {
	const canvas = layers[which];
	if (canvas.width !== target.width || canvas.height !== target.height) {
		canvas.width = target.width;
		canvas.height = target.height;
	}
	const ctx = canvas.getContext("2d");
	ctx.clearRect(0, 0, canvas.width, canvas.height);
	ctx.lineCap = ctx.lineJoin = "round";
	return ctx;
}

function line(ctx, points, width, color) {
	ctx.beginPath();
	points.forEach(([x, y], i) => (i ? ctx.lineTo(x, y) : ctx.moveTo(x, y)));
	ctx.lineWidth = width;
	ctx.strokeStyle = color;
	ctx.stroke();
}

/** The elbow hangs beside the body, and follows when the hand goes farther than the forearm is long. */
function elbow(shoulder, wrist, outside, h) {
	const rest = [shoulder[0] + 0.05 * h * outside + 0.25 * (wrist[0] - shoulder[0]), shoulder[1] + 0.33 * h];
	const [dx, dy] = [rest[0] - wrist[0], rest[1] - wrist[1]];
	const pull = Math.min((0.34 * h) / Math.hypot(dx, dy), 1);
	return [wrist[0] + dx * pull, wrist[1] + dy * pull];
}

function drawBody(ctx, box, hands) {
	const h = box.h;
	const x = box.x + box.w / 2;
	const y = box.y;
	const color = "#c5d4e0";
	ctx.fillStyle = color;
	ctx.beginPath();
	ctx.ellipse(x, y + 0.25 * h, 0.105 * h, 0.135 * h, 0, 0, 7);
	ctx.fill();
	line(ctx, [[x, y + 0.36 * h], [x, y + 0.52 * h]], 0.085 * h, color);
	const shoulder = 0.205 * h;
	ctx.beginPath();
	ctx.moveTo(x - shoulder, y + 0.6 * h);
	ctx.quadraticCurveTo(x - 0.17 * h, y + 0.5 * h, x, y + 0.49 * h);
	ctx.quadraticCurveTo(x + 0.17 * h, y + 0.5 * h, x + shoulder, y + 0.6 * h);
	ctx.lineTo(x + 0.17 * h, y + 1.05 * h);
	ctx.lineTo(x - 0.17 * h, y + 1.05 * h);
	ctx.closePath();
	ctx.fill();
	for (const [side, outside] of [["left", -1], ["right", 1]]) {
		const from = [x + outside * shoulder * 0.93, y + 0.6 * h];
		const hand = hands[side];
		// A hand that is not there rests out of the picture.
		const wrist = hand
			? at(box, hand.points[0])
			: [x + outside * 0.3 * h, y + 1.12 * h];
		const bend = elbow(from, wrist, outside, h);
		line(ctx, [from, bend], 0.095 * h, color);
		line(ctx, [bend, wrist], 0.072 * h, color);
	}
}

const isTurned = ({ turn }) => Math.cos((turn * Math.PI) / 180) < 0;
const at = (box, [x, y]) => [box.x + x * box.w, box.y + y * box.h];

function drawHand(ctx, box, side, hand) {
	const { front, back, edge } = HAND[side];
	const unit = hand.size * box.h;
	const turned = isTurned(hand);
	const color = turned ? back : front;
	const p = hand.points.map((point) => at(box, point));
	const depth = (joints) => joints.reduce((sum, i) => sum + hand.points[i][2], 0) / joints.length;
	const parts = [{ palm: true, depth: depth(PALM_EDGE) }];
	for (let finger = 0; finger < 5; finger++) {
		const joints = [1, 2, 3, 4].map((i) => i + 4 * finger);
		parts.push({ finger, joints, depth: depth(joints.slice(1)) });
	}
	// The farthest first.
	parts.sort((a, b) => b.depth - a.depth);
	// The wrist is a third as wide as the knuckles are apart, on both sides of its joint.
	const across = [0, 1].map((k) => (p[5][k] - p[17][k]) / 3);
	const wrist = [-1, 1].map((s) => [p[0][0] + s * across[0], p[0][1] + s * across[1]]);
	for (const { palm, finger, joints } of parts) {
		if (palm) {
			ctx.beginPath();
			[wrist[1], ...PALM_EDGE.map((i) => p[i]), wrist[0]].forEach((point, n) =>
				n ? ctx.lineTo(...point) : ctx.moveTo(...point),
			);
			ctx.closePath();
			for (const [width, style] of [[0.36, edge], [0.28, color]]) {
				ctx.lineWidth = width * unit;
				ctx.strokeStyle = style;
				ctx.stroke();
			}
			ctx.fillStyle = color;
			ctx.fill();
			continue;
		}
		const width = FINGER_WIDTH[finger] * unit;
		const way = joints.map((i) => p[i]);
		line(ctx, way, width + 0.08 * unit, edge);
		line(ctx, way, width, color);
		if (turned) {
			// A nail, so nobody shows the palm by mistake.
			const [tip, before] = [p[joints[3]], p[joints[2]]];
			const angle = Math.atan2(tip[1] - before[1], tip[0] - before[0]);
			ctx.beginPath();
			ctx.ellipse(tip[0], tip[1], width * 0.34, width * 0.26, angle, 0, 7);
			ctx.fillStyle = "#fff4e6";
			ctx.fill();
		}
	}
	const low = [0, 1].map((k) => 0.6 * p[0][k] + 0.4 * at(box, hand.at)[k]);
	ctx.fillStyle = edge;
	ctx.font = `700 ${0.3 * unit}px system-ui, sans-serif`;
	ctx.textAlign = "center";
	ctx.textBaseline = "middle";
	ctx.fillText(side, ...low);
}

/** Where the hand goes next: dots that lead there. */
function drawWay(ctx, box, side, hand, way) {
	const unit = hand.size * box.h;
	let last = at(box, hand.at);
	const color = HAND[side].front;
	for (const [i, point] of way.entries()) {
		const next = at(box, point);
		if (Math.hypot(next[0] - last[0], next[1] - last[1]) < 0.28 * unit) continue;
		last = next;
		ctx.globalAlpha = 0.9 - (0.7 * i) / way.length;
		ctx.beginPath();
		ctx.arc(...next, 0.07 * unit, 0, 7);
		ctx.fillStyle = color;
		ctx.fill();
	}
	ctx.globalAlpha = 1;
}

/** A ring that closes with the fingers. */
function drawPinch(ctx, box, { size, pinch }) {
	const unit = size * box.h;
	const open = Math.min(pinch.gap / 0.9, 1);
	const [x, y] = at(box, pinch.at);
	ctx.beginPath();
	ctx.arc(x, y, (0.2 + 0.45 * open) * unit, 0, 7);
	ctx.lineWidth = (0.09 - 0.05 * open) * unit;
	ctx.strokeStyle = open < 0.3 ? "#ffffff" : `rgba(255, 255, 255, ${0.75 - 0.5 * open})`;
	ctx.stroke();
}

/**
 * `box` is where the 4:3 picture is on the canvas. `ways` holds, for each side, where its palm will
 * be in the next moments.
 */
export function drawFigure(ctx, box, hands, { body = true, ways = {} } = {}) {
	console.assert(Math.abs(box.w / box.h - ASPECT) < 0.01);
	if (body) {
		drawBody(layer(0, ctx.canvas), box, hands);
		ctx.globalAlpha = 0.3;
		ctx.drawImage(layers[0], 0, 0);
	}
	// A hand that shows its back or takes something is nearer to the camera than one held open.
	const near = (side) => (isTurned(hands[side]) ? 2 : hands[side].pinch ? 1 : 0);
	const there = ["left", "right"].filter((side) => hands[side]).sort((a, b) => near(a) - near(b));
	const front = layer(1, ctx.canvas);
	for (const side of there) drawHand(front, box, side, hands[side]);
	ctx.globalAlpha = 0.82;
	ctx.drawImage(layers[1], 0, 0);
	ctx.globalAlpha = 1;
	for (const side of there) {
		if (ways[side]) drawWay(ctx, box, side, hands[side], ways[side]);
		if (hands[side].pinch) drawPinch(ctx, box, hands[side]);
	}
}
