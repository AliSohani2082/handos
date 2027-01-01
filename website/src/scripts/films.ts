// Plays the film of an example while it is on the screen, and marks in the list below it what
// happens at the moment. Without this script the films wait for a click.
const still = matchMedia('(prefers-reduced-motion: reduce)');

for (const figure of document.querySelectorAll<HTMLElement>('.example-film')) {
	const video = figure.querySelector('video');
	if (!video) continue;
	const events = [...figure.querySelectorAll<HTMLElement>('[data-t]')];

	const mark = () => {
		// Several things can happen at once; all of the last moment are marked.
		const past = events.filter((event) => Number(event.dataset.t) <= video.currentTime + 0.05);
		const last = past.at(-1)?.dataset.t;
		for (const event of events) {
			event.toggleAttribute('data-now', event.dataset.t === last && video.currentTime > 0);
		}
	};
	for (const name of ['timeupdate', 'seeked']) video.addEventListener(name, mark);

	// Who pauses a film wants it to stay so.
	let ours = false;
	let stopped = false;
	video.addEventListener('pause', () => {
		if (!ours) stopped = true;
		ours = false;
	});
	video.addEventListener('play', () => (stopped = false));
	new IntersectionObserver(
		([entry]) => {
			if (!entry) return;
			if (entry.isIntersecting && !stopped && !still.matches) {
				video.play().catch(() => {});
			} else if (!entry.isIntersecting && !video.paused) {
				ours = true;
				video.pause();
			}
		},
		{ threshold: 0.6 },
	).observe(video);
}
