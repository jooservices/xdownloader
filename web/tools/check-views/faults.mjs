import { sizeLabel } from './job.mjs';

/** A touch area must be at least this many px wide and high on a phone. */
export const MIN_TOUCH = 44;
/** Windows narrower than this are phones. */
export const PHONE_WIDTH = 600;
const CAP = 8;

/** One finding: its kind (a note is not a fault) and the text that follows the size in the output. */
export function fault(kind, text) {
  return { kind, text };
}

export function scrollFaults({ page, wide }) {
  const faults = [];
  if (page.width > page.window) {
    faults.push(fault('scroll', `the page is ${page.width} px wide in a window of ${page.window} px`));
  }
  for (const name of wide) {
    faults.push(fault('scroll', `"${name}" scrolls sideways inside its box`));
  }
  return faults;
}

export function cutFaults({ controls }) {
  return controls.flatMap((control) => control.cut.map((text) => fault('cut', `cut text "${text}"`)));
}

export function touchFaults({ controls }, [width]) {
  if (width >= PHONE_WIDTH) {
    return [];
  }
  return controls
    .map((control) => ({ ...control, width: Math.round(control.width), height: Math.round(control.height) }))
    .filter((control) => control.width < MIN_TOUCH || control.height < MIN_TOUCH)
    .map((control) =>
      fault('touch', `touch area ${control.width}x${control.height} px, ${MIN_TOUCH} needed: "${control.name}"`),
    );
}

export function fontFaults({ fonts }) {
  return fonts.map((family) => fault('font', `font not loaded: ${family}`));
}

export function axeFaults(violations) {
  return violations.map((rule) =>
    fault('axe', `axe ${rule.id} x${rule.count}: ${rule.html.replace(/\s+/g, ' ').slice(0, 120)}`),
  );
}

export function focusFaults({ stops }) {
  return stops
    .filter((stop) => !stop.indicator)
    .map((stop) => fault('focus', `focus not visible on "${stop.name}"`));
}

export function outsideFaults(origins) {
  return [...origins].sort().map((origin) => fault('outside', `blocked a request to ${origin}`));
}

/** At most `cap` faults of a kind; the rest is counted in one more line of that kind. */
export function capped(faults, cap = CAP) {
  const counts = new Map();
  const kept = [];
  for (const item of faults) {
    const count = (counts.get(item.kind) ?? 0) + 1;
    counts.set(item.kind, count);
    if (count <= cap) {
      kept.push(item);
    }
  }
  for (const [kind, count] of counts) {
    if (count > cap) {
      kept.push(fault(kind, `... and ${count - cap} more`));
    }
  }
  return kept;
}

export function formatFault(view, config, item) {
  return `${view.code} ${sizeLabel(config)} ${config[2]} ${config[3]}: ${item.text}`;
}

export function formatNote(view, item) {
  return `${view.code}: ${item.text}`;
}
