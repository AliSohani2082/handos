// The button on top of a page: it copies the page as Markdown, and opens a chat about it.

/** Whether a chat service can open this address. */
function isPublic({ hostname }: Location) {
	if (hostname.startsWith('[') || !hostname.includes('.')) return false;
	return !/^(127|10|192\.168|172\.(1[6-9]|2\d|3[01])|169\.254)\.|\.(local|localhost|internal|lan|home|test)$/.test(hostname);
}

/** Has to be called while the click is handled: browsers let a page write to the clipboard only then. */
async function copy(text: Promise<string>) {
	if (navigator.clipboard && 'ClipboardItem' in window) {
		const blob = text.then((value) => new Blob([value], { type: 'text/plain' }));
		return navigator.clipboard.write([new ClipboardItem({ 'text/plain': blob })]);
	}
	// Without HTTPS there is no `navigator.clipboard`.
	const area = document.createElement('textarea');
	area.value = await text;
	area.style.position = 'fixed';
	area.style.opacity = '0';
	document.body.append(area);
	area.select();
	const done = document.execCommand('copy');
	area.remove();
	if (!done) throw new Error('the browser refused');
}

class PageActions extends HTMLElement {
	private text?: Promise<string>;

	connectedCallback() {
		const button = this.querySelector<HTMLButtonElement>('.copy')!;
		const label = button.querySelector('span')!;
		const menu = this.querySelector('details')!;
		const status = this.querySelector<HTMLElement>('[role=status]')!;
		const reachable = isPublic(location);
		for (const hidden of this.querySelectorAll<HTMLElement>('.copy, li:not(.paste)')) hidden.hidden = false;
		this.querySelector<HTMLElement>('.paste')!.hidden = reachable;

		let timer = 0;
		const copyPage = async () => {
			let said = 'Copied';
			try {
				await copy(this.markdown());
				button.toggleAttribute('data-copied', true);
			} catch {
				said = 'Not copied';
			}
			label.textContent = said;
			status.textContent = said === 'Copied' ? 'The page is copied as Markdown' : 'The page could not be copied';
			clearTimeout(timer);
			timer = window.setTimeout(() => {
				label.textContent = 'Copy page';
				status.textContent = '';
				button.removeAttribute('data-copied');
			}, 2500);
		};
		button.addEventListener('click', copyPage);
		// So that the text is there by the time of the click.
		for (const event of ['pointerenter', 'focusin']) {
			this.addEventListener(event, () => void this.markdown().catch(() => {}), { once: true });
		}

		const { title, markdown } = this.dataset;
		for (const chat of this.querySelectorAll<HTMLAnchorElement>('[data-chat]')) {
			const prompt = reachable
				? `Read ${new URL(markdown!, location.href).href}, the page "${title}" of the documentation of handOs. Then answer my questions about it.`
				: `I will paste the page "${title}" of the documentation of handOs, which controls a Linux desktop with hand gestures. Read it, then answer my questions about it.\n\n`;
			chat.href = chat.dataset.chat + encodeURIComponent(prompt);
			if (!reachable) chat.addEventListener('click', copyPage);
		}

		menu.addEventListener('keydown', (event) => {
			if (event.key !== 'Escape' || !menu.open) return;
			menu.open = false;
			menu.querySelector('summary')!.focus();
		});
		menu.addEventListener('focusout', ({ relatedTarget }) => {
			if (relatedTarget && !menu.contains(relatedTarget as Node)) menu.open = false;
		});
		document.addEventListener('click', ({ target }) => {
			if (!menu.contains(target as Node) || (target as Element).closest('a')) menu.open = false;
		});
	}

	private markdown() {
		this.text ??= fetch(this.dataset.markdown!).then((response) => {
			if (!response.ok) throw new Error(`${response.status}`);
			return response.text();
		});
		// A failure is not kept, so that the next click tries again.
		this.text.catch(() => (this.text = undefined));
		return this.text;
	}
}
customElements.define('page-actions', PageActions);
