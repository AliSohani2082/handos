// The recorder: shows a scene, films you while you follow it, and sends the take to record.py.
import { drawFigure } from "./draw.js";
import { hands, seconds, slowed } from "./figure.js";

const COUNT = 3;
const COUNT_MS = 1000;
/** Goes on filming after the last movement, which you make a little later than the figure. */
const TAIL_MS = 1500;
/** Between two rounds of the demonstration. */
const REST_MS = 1600;
/** Words come before the movement they describe. */
const AHEAD_MS = 600;
/** How far ahead the dots show where a hand goes. */
const WAY_MS = 1300;
const SPEEDS = [0.4, 0.5, 0.6, 0.7, 0.85, 1];
const MIMES = ["video/webm;codecs=vp8", "video/webm", "video/mp4"];

const $ = (id) => document.getElementById(id);
const [live, take, canvas, stage] = ["live", "take", "figure", "stage"].map($);
const pen = canvas.getContext("2d");

let scenes = [];
let scene = null;
/** The scene at the speed that is set, and how long it takes then. */
let shown = null;
let length = 0;
/** demo, count, record, review or send. */
let phase = "demo";
/** When the scene began, on the clock of `performance.now()`. */
let zero = 0;
/** Counts up with every countdown and recording, so that a cancelled one can tell. */
let attempt = 0;
let speed = 0.6;
let voice = true;
/** The step that was announced last; `null` keeps quiet, as from the second demonstration on. */
let announced = -1;
/** The stream of the camera, and what `getUserMedia` calls it. */
let camera = null;
let cameraId = "";
let recorder = null;
/** The film to look at: `{ blob, url, about }`. */
let shot = null;
/** What the test bench does and what it found, as record.py tells it. */
let tests = { waiting: [], troubles: {}, faults: {}, report: false };
/** The request that carries a take to the server. */
let upload = null;

// What the keys do. Every phase lists its own, and the page shows them all.
const KEYS = {
	demo: [
		{ keys: { Space: count }, label: "Record", main: true },
		{ keys: { P: again }, label: "Show it again" },
		{ keys: { "←": () => step(-1), "→": () => step(1) }, label: "Scene" },
		{ keys: { "−": () => faster(-1), "+": () => faster(1) }, label: () => `Speed ${speed}×` },
		{ keys: { V: toggleVoice }, label: () => `Voice ${voice ? "on" : "off"}` },
		{ keys: { C: nextCamera }, label: "Camera" },
		{ keys: { E: results }, label: "Results", when: () => tests.report },
		{ keys: { "?": () => $("help").showModal() }, label: "Help" },
	],
	count: [{ keys: { Esc: cancel }, label: "Cancel" }],
	record: [
		{ keys: { Space: stop }, label: "Stop", main: true },
		{ keys: { R: count }, label: "Start over" },
		{ keys: { Esc: cancel }, label: "Cancel" },
	],
	review: [
		{ keys: { Enter: submit }, label: "Submit", main: true },
		{ keys: { R: count }, label: "Redo" },
		{ keys: { Space: replay }, label: "Watch again" },
		{ keys: { S: save }, label: "Save on this computer" },
		{ keys: { C: nextCamera }, label: "Camera", when: () => !camera },
		{ keys: { Esc: cancel }, label: "Throw away" },
	],
	send: [{ keys: { Esc: () => upload.abort() }, label: "Not now" }],
};
const NAMES = { " ": "Space", Escape: "Esc", ArrowLeft: "←", ArrowRight: "→", "-": "−", "=": "+", _: "−" };
/** Keys that write something else on a keyboard for another script, by their place. */
const PLACES = { Minus: "−", Equal: "+", Slash: "?" };

function nameOf({ key, code }) {
	if (key.length > 1) return NAMES[key] ?? key;
	// Persian, Russian and other letters: what the key has beside them.
	if (key > "~") return PLACES[code] ?? code.replace(/^Key/, "");
	return NAMES[key] ?? key.toUpperCase();
}

addEventListener("keydown", (event) => {
	if (event.ctrlKey || event.altKey || event.metaKey) return;
	if ($("help").open) {
		event.preventDefault();
		return $("help").close();
	}
	const key = nameOf(event);
	// A button reached with Tab does its own thing.
	if (event.target.closest?.("button") && ["Space", "Enter"].includes(key)) return;
	const entry = KEYS[phase].find(({ keys, when }) => key in keys && (!when || when()));
	if (!entry) return;
	event.preventDefault();
	if (!event.repeat) entry.keys[key]();
});
$("help").addEventListener("click", () => $("help").close());
// A take that is only here would be lost.
addEventListener("beforeunload", (event) => shot && event.preventDefault());

function button(content, run, className) {
	const element = document.createElement("button");
	element.type = "button";
	element.append(...content);
	if (className) element.className = className;
	element.addEventListener("click", (event) => {
		// A mouse click must not leave the focus here: Space would press the button again.
		if (event.detail) element.blur();
		run();
	});
	return element;
}

function kbd(name) {
	const element = document.createElement("kbd");
	element.textContent = name;
	return element;
}

const labelOf = ({ label }) => (typeof label === "function" ? label() : label);

/** Moves on to another phase and shows what can be done there. */
function enter(next) {
	phase = next;
	stage.classList.toggle("recording", phase === "record");
	document.querySelector("footer").classList.toggle("recording", phase === "record");
	live.hidden = phase === "review" || phase === "send";
	take.hidden = !live.hidden;
	$("badge").textContent = { record: "● Recording", review: "Your take", send: "Sending …" }[phase] ?? "";
	if (phase !== "count") $("count").textContent = "";
	showKeys();
}

function showKeys() {
	$("keys").replaceChildren(
		...KEYS[phase].filter(({ when }) => !when || when()).map((entry) => {
			const keys = Object.entries(entry.keys);
			if (keys.length === 1) {
				const [[name, run]] = keys;
				return button([kbd(name), labelOf(entry)], run, entry.main ? "main" : "");
			}
			const group = document.createElement("span");
			group.append(...keys.map(([name, run]) => button([kbd(name)], run)), labelOf(entry));
			return group;
		}),
	);
}

function notice(text) {
	$("notice").textContent = text;
	$("notice").hidden = !text;
}

// Scenes.

function show(which) {
	scene = which;
	$("title").textContent = scene.title;
	$("about").textContent = scene.about;
	pace();
}

/** Shows the scene from its beginning, at the speed that is set. */
function pace() {
	shown = slowed(scene, speed);
	length = seconds(shown);
	$("timeline").querySelectorAll("i").forEach((mark) => mark.remove());
	for (const { t } of shown.steps) {
		const mark = document.createElement("i");
		mark.style.left = `${(100 * t) / length}%`;
		$("timeline").append(mark);
	}
	listScenes();
	again();
}

function listScenes() {
	const done = scenes.filter(({ takes }) => takes).length;
	$("scenes").replaceChildren(
		...scenes.map((each, i) => {
			const [mark, title, about] = ["span", "strong", "small"].map((tag) => document.createElement(tag));
			mark.className = "mark";
			mark.textContent = each.takes ? "✓" : i + 1;
			title.textContent = each.title;
			const takes = each.takes ? `, ${each.takes} ${each.takes === 1 ? "take" : "takes"}` : "";
			about.textContent = `${Math.round(seconds(slowed(each, speed)))} s${takes}`;
			const element = button([mark, title, about, outcome(each)], () => phase === "demo" && show(each));
			if (each === scene) element.setAttribute("aria-current", "true");
			const item = document.createElement("li");
			item.classList.toggle("done", each.takes > 0);
			item.append(element);
			return item;
		}),
	);
	$("scenes").querySelector("[aria-current]")?.scrollIntoView({ block: "nearest" });
	$("progress").textContent = done === scenes.length ? "All recorded, thank you!" : `${done} of ${scenes.length} recorded`;
}

/** What became of the last take of a scene. */
function outcome({ name, takes }) {
	const element = document.createElement("small");
	element.className = "outcome";
	const [faults, trouble] = [tests.faults[name], tests.troubles[name]];
	if (!takes) return element;
	if (tests.running === name) element.textContent = `Test: ${tests.step}`;
	else if (tests.waiting.includes(name)) element.textContent = "Waits for its test";
	else if (trouble) {
		element.classList.add("bad");
		element.textContent = `Not tested: ${trouble}`;
	} else if (faults !== undefined) {
		element.classList.add(faults ? "bad" : "good");
		element.textContent = faults ? `${faults} ${faults === 1 ? "thing" : "things"} went wrong` : "Went as expected";
	}
	return element;
}

async function askTests() {
	const before = JSON.stringify(tests);
	try {
		tests = await (await fetch("tests")).json();
	} catch {
		return; // Whoever records or submits hears about it.
	}
	if (JSON.stringify(tests) === before) return;
	listScenes();
	showKeys();
}

function results() {
	open("results/", "results");
}

function step(by) {
	show(scenes.at((scenes.indexOf(scene) + by) % scenes.length));
}

/** Demonstrates the scene from its beginning. */
function again() {
	zero = performance.now() + REST_MS / 2;
	announced = -1;
	enter("demo");
}

function faster(by) {
	speed = SPEEDS.at(Math.min(Math.max(SPEEDS.indexOf(speed) + by, 0), SPEEDS.length - 1));
	pace();
}

// Sound.

function toggleVoice() {
	voice = !voice;
	window.speechSynthesis?.cancel();
	showKeys();
}

function say(text) {
	if (!voice || !window.speechSynthesis) return;
	speechSynthesis.cancel();
	const words = new SpeechSynthesisUtterance(text);
	words.lang = "en-US";
	words.rate = 1.1;
	speechSynthesis.speak(words);
}

let sound = null;

function beep(pitch) {
	sound ??= new AudioContext();
	const [tone, volume, now] = [sound.createOscillator(), sound.createGain(), sound.currentTime];
	tone.frequency.value = pitch;
	volume.gain.setValueAtTime(0.15, now);
	volume.gain.exponentialRampToValueAtTime(0.001, now + 0.18);
	tone.connect(volume).connect(sound.destination);
	tone.start(now);
	tone.stop(now + 0.2);
}

// The camera.

const PROBLEMS = {
	NotAllowedError: "Allow this page to use the camera, then press C.",
	NotFoundError: "There is no camera. Plug one in, then press C.",
	NotReadableError: "Another program uses the camera. If it is handOs, type “handos pause”, then press C.",
	AbortError: "Another program uses the camera. If it is handOs, type “handos pause”, then press C.",
};

async function openCamera(id) {
	closeCamera();
	try {
		if (!navigator.mediaDevices) throw new Error("Open this page as http://localhost, not by another name.");
		camera = await navigator.mediaDevices.getUserMedia({
			// What handOs asks for as well.
			video: { width: { ideal: 640 }, height: { ideal: 480 }, frameRate: { ideal: 30 }, deviceId: id && { exact: id } },
		});
	} catch (error) {
		$("camera").textContent = "";
		return notice(PROBLEMS[error.name] ?? `The camera does not start: ${error.message}`);
	}
	notice("");
	const [track] = camera.getVideoTracks();
	cameraId = track.getSettings().deviceId;
	track.addEventListener("ended", () => {
		if (["count", "record"].includes(phase)) cancel();
		closeCamera();
		notice("The camera went away. Press C to open it again.");
		showKeys();
	});
	live.srcObject = camera;
	showKeys();
}

function closeCamera() {
	camera?.getTracks().forEach((track) => track.stop());
	camera = live.srcObject = null;
}

async function nextCamera() {
	const all = (await navigator.mediaDevices.enumerateDevices()).filter(({ kind }) => kind === "videoinput");
	const now = camera ? all.findIndex(({ deviceId }) => deviceId === cameraId) : -1;
	await openCamera(all.length > 1 ? all[(now + 1) % all.length].deviceId : undefined);
}

/** When the last pictures of the camera came. */
const pictures = [];

function countPictures(now) {
	pictures.push(now);
	while (pictures.length > 60) pictures.shift();
	live.requestVideoFrameCallback(countPictures);
}
if (live.requestVideoFrameCallback) live.requestVideoFrameCallback(countPictures);

/** Pictures per second, or 0 as long as nobody knows. */
function rate() {
	const [first, last] = [pictures[0], pictures.at(-1)];
	return pictures.length > 20 ? ((pictures.length - 1) * 1000) / (last - first) : 0;
}

setInterval(() => {
	if (!camera || live.hidden || !live.videoWidth) return pictures.splice(0);
	const now = Math.round(rate());
	const slow = now > 0 && now < 24;
	const told = now ? `, ${slow ? "only " : ""}${now} pictures a second${slow ? ". More light helps" : ""}` : "";
	$("camera").textContent = `Camera: ${live.videoWidth}×${live.videoHeight}${told}`;
	$("camera").classList.toggle("poor", slow);
}, 1000);

// A take.

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** 3, 2, 1, and the scene starts. The film starts with the countdown, which gives it a run-up. */
async function count() {
	if (!camera) return notice("There is no picture to record. Press C to open the camera.");
	discard();
	const mine = ++attempt;
	const mimeType = MIMES.find((type) => MediaRecorder.isTypeSupported(type));
	const parts = [];
	const film = new MediaRecorder(camera, { mimeType, videoBitsPerSecond: 8_000_000 });
	const id = crypto.getRandomValues(new Uint32Array(1))[0].toString(16).padStart(8, "0");
	const about = { id, scene: scene.name, speed, width: live.videoWidth, height: live.videoHeight, type: mimeType };
	recorder = film;
	film.addEventListener("dataavailable", ({ data }) => parts.push(data));
	film.addEventListener("stop", () => mine === attempt && review(new Blob(parts, { type: mimeType }), about));
	announced = null;
	enter("count");
	const started = new Promise((resolve) => film.addEventListener("start", () => resolve(performance.now())));
	film.start();
	const start = await started;
	for (let number = COUNT; number > 0; number--) {
		if (mine !== attempt) return;
		$("count").textContent = number;
		beep(440);
		await sleep(COUNT_MS);
	}
	if (mine !== attempt) return;
	beep(880);
	zero = performance.now();
	about.zero_ms = Math.round(zero - start);
	announced = -1;
	enter("record");
}

function stop() {
	recorder.stop();
}

/** Forgets the film, finished or not. */
function discard() {
	attempt++;
	if (recorder && recorder.state !== "inactive") recorder.stop();
	recorder = null;
	take.pause();
	take.removeAttribute("src");
	if (shot) URL.revokeObjectURL(shot.url);
	shot = null;
	window.speechSynthesis?.cancel();
	notice("");
}

function cancel() {
	discard();
	again();
}

function review(blob, about) {
	window.speechSynthesis?.cancel();
	shot = { blob, about, url: URL.createObjectURL(blob) };
	take.src = shot.url;
	enter("review");
	replay();
}

function replay() {
	take.currentTime = 0;
	take.play();
}
take.addEventListener("ended", replay);

/** Gives the take to record.py, which answers with the number of takes. */
function send({ blob, about }) {
	return new Promise((resolve, reject) => {
		// `fetch` does not tell how far it is.
		upload = new XMLHttpRequest();
		upload.responseType = "json";
		upload.upload.addEventListener("progress", ({ loaded, total }) => {
			$("badge").textContent = `Sending … ${Math.floor((100 * loaded) / total)} %`;
		});
		upload.addEventListener("load", () => {
			const { takes, error = `error ${upload.status}` } = upload.response ?? {};
			if (takes) resolve(takes);
			else reject(new Error(`The take was not sent: ${error}.`));
		});
		upload.addEventListener("error", () => reject(new Error("The connection broke. Is record.sh still running?")));
		upload.addEventListener("abort", () => reject(new Error("The take was not sent.")));
		upload.open("POST", "takes");
		upload.setRequestHeader("X-Take", JSON.stringify(about));
		upload.send(blob);
	});
}

async function submit() {
	enter("send");
	try {
		scene.takes = await send(shot);
	} catch (error) {
		enter("review");
		return notice(`${error.message} Press Enter to send it, or S to save it on this computer.`);
	}
	askTests();
	discard();
	beep(660);
	const here = scenes.indexOf(scene);
	const order = [...scenes.slice(here + 1), ...scenes.slice(0, here)];
	show(order.find(({ takes }) => !takes) ?? scene);
}

function save() {
	const link = document.createElement("a");
	link.href = shot.url;
	link.download = `${shot.about.scene}.${shot.about.type.includes("mp4") ? "mp4" : "webm"}`;
	link.click();
}

// Every picture of the page.

/** Seconds since the scene began. */
function time(now) {
	if (phase === "count") return 0;
	return shot ? take.currentTime - shot.about.zero_ms / 1000 : (now - zero) / 1000;
}

function tick(now) {
	requestAnimationFrame(tick);
	if (!scene) return;
	if (phase === "demo" && time(now) > length + REST_MS / 1000) {
		zero = now + REST_MS / 2;
		announced = null;
	}
	if (phase === "record" && time(now) > length + TAIL_MS / 1000 && recorder.state === "recording") stop();
	const t = Math.min(Math.max(time(now), 0), length);
	showWords(t);
	$("done").style.width = `${(100 * t) / length}%`;
	const pixels = canvas.getBoundingClientRect();
	const [w, h] = [pixels.width * devicePixelRatio, pixels.height * devicePixelRatio].map(Math.round);
	if (canvas.width !== w || canvas.height !== h) [canvas.width, canvas.height] = [w, h];
	pen.clearRect(0, 0, w, h);
	pen.globalAlpha = 1;
	drawFigure(pen, { x: 0, y: 0, w, h }, hands(shown, t), { ways: shot ? {} : ways(t) });
}

/** Where the palms are in the next moments. */
function ways(t) {
	const way = { left: [], right: [] };
	for (let ahead = 100; ahead <= WAY_MS; ahead += 100) {
		const later = hands(shown, Math.min(t + ahead / 1000, length));
		for (const side of ["left", "right"]) if (later[side]) way[side].push(later[side].at);
	}
	return way;
}

function showWords(t) {
	const now = shown.steps.findLastIndex((step) => step.t <= t + AHEAD_MS / 1000);
	const next = shown.steps[now + 1];
	$("now").textContent = shown.steps[now]?.say ?? "";
	$("next").textContent = next ? `Then: ${next.say}` : "";
	if (announced === null || now <= announced) return;
	announced = now;
	say(shown.steps[now].say);
}

// The start.

for (const [when, title] of [["demo", "Before"], ["record", "While you record"], ["review", "Afterwards"]]) {
	const [heading, list] = [document.createElement("h3"), document.createElement("dl")];
	heading.textContent = title;
	for (const entry of KEYS[when]) {
		const [term, text] = [document.createElement("dt"), document.createElement("dd")];
		term.append(...Object.keys(entry.keys).map(kbd));
		text.textContent = labelOf(entry).replace(/ (on|off|[\d.]+×)$/, "");
		list.append(term, text);
	}
	const group = document.createElement("section");
	group.append(heading, list);
	$("all-keys").append(group);
}
enter("demo");
requestAnimationFrame(tick);
openCamera();
try {
	const answer = await (await fetch("scenes")).json();
	if (answer.error) throw new Error(answer.error);
	scenes = answer;
	show(scenes.find(({ takes }) => !takes) ?? scenes[0]);
	await askTests();
	setInterval(() => (tests.running || tests.waiting.length) && askTests(), 2000);
} catch (error) {
	notice(`The scenes do not load: ${error.message}`);
}
