// The films of a scene run together: whatever you do to one of them happens to all.
/** Seconds that two films may be apart. */
const APART = 0.15;
/** Seconds before a moment, to see it coming. */
const BEFORE = 0.7;

for (const scene of document.querySelectorAll("section")) {
	const films = [...scene.querySelectorAll("video")];
	/** The one that was touched last leads. */
	let lead = films[0];

	const follow = () => {
		for (const film of films) {
			if (film === lead) continue;
			if (Math.abs(film.currentTime - lead.currentTime) > APART) film.currentTime = lead.currentTime;
			if (lead.paused || film.currentTime >= film.duration) film.pause();
			else if (film.paused) film.play();
		}
	};
	for (const film of films) {
		// One of them is loud enough: the first with a desktop, where the loudspeaker is part of the test.
		film.muted = film !== (films[1] ?? films[0]);
		film.addEventListener("pointerdown", () => (lead = film));
		film.addEventListener("keydown", () => (lead = film));
		for (const event of ["play", "pause", "seeked", "timeupdate"]) {
			film.addEventListener(event, () => film === lead && follow());
		}
	}
	for (const moment of scene.querySelectorAll("button[data-t]")) {
		moment.addEventListener("click", () => {
			if (!lead) return;
			lead.currentTime = Math.min(Math.max(moment.dataset.t - BEFORE, 0), lead.duration || 0);
			lead.play();
			scene.querySelector(".films").scrollIntoView({ block: "nearest", behavior: "smooth" });
		});
	}
}
