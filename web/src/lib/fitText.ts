/**
 * Makes a text box as tall as its text, from `min` up to `max` px; past that it
 * scrolls. The border counts (the boxes are border-box, and `scrollHeight` leaves it
 * out), or an empty box is 2 px short of its own line and shows a scroll bar (#729).
 */
export function fitText(el: HTMLTextAreaElement, max: number, min = 0): void {
  el.style.height = "auto";
  const wanted = el.scrollHeight + el.offsetHeight - el.clientHeight;
  el.style.height = `${Math.min(Math.max(wanted, min), max)}px`;
  // scrollHeight is rounded, so a line of 22.4 px could still leave a bar.
  el.style.overflowY = wanted > max ? "auto" : "hidden";
}
