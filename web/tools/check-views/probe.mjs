// The two functions in this file run inside the page. Playwright sends them as text, so each of them
// may use only its own arguments and what it defines itself: no import and no constant of this file.

/**
 * Reads sizes and styles of the page and puts the focus on each control once. It decides nothing:
 * faults.mjs reads what it returns.
 */
export function inspect(doc) {
  const win = doc.defaultView;
  const controlSelector = [
    'button',
    'a[href]',
    'input:not([type="hidden"])',
    'select',
    'textarea',
    'summary',
    '[role="button"]',
    '[role="tab"]',
    '[role="menuitem"]',
    '[role="menuitemcheckbox"]',
    '[role="menuitemradio"]',
    '[role="switch"]',
    '[role="checkbox"]',
    '[role="radio"]',
    '[role="option"]',
    '[role="link"]',
  ].join(',');
  const focusSelector =
    'a[href],button,input:not([type="hidden"]),select,textarea,summary,[tabindex],[contenteditable=""],[contenteditable="true"]';
  const looks = [
    'outlineStyle',
    'outlineWidth',
    'outlineColor',
    'boxShadow',
    'borderTopColor',
    'borderRightColor',
    'borderBottomColor',
    'borderLeftColor',
    'backgroundColor',
    'color',
    'textDecorationLine',
  ];

  const shown = (el) => {
    const box = el.getBoundingClientRect();
    return box.width > 1 && box.height > 1 && win.getComputedStyle(el).visibility !== 'hidden';
  };
  const said = (text) => text.replace(/\s+/g, ' ').trim().slice(0, 60);
  const nameOf = (el) => said(el.getAttribute('aria-label') || el.textContent) || el.tagName.toLowerCase();
  const boxName = (el) => el.getAttribute('aria-label') ?? el.getAttribute('role') ?? el.tagName.toLowerCase();
  const clipped = (el) => {
    const style = win.getComputedStyle(el);
    const across = /hidden|clip/.test(style.overflowX) && el.scrollWidth > el.clientWidth + 1;
    const down = /hidden|clip/.test(style.overflowY) && el.scrollHeight > el.clientHeight + 1;
    return across || down;
  };
  const hasText = (el) => [...el.childNodes].some((node) => node.nodeType === 3 && node.nodeValue.trim() !== '');
  const cutTexts = (control) =>
    [control, ...control.querySelectorAll('*')]
      .filter((el) => hasText(el) && clipped(el))
      .map((el) => said(el.textContent));
  const areaOf = (control) => {
    const box = (control.closest('label') ?? control).getBoundingClientRect();
    return { width: box.width, height: box.height };
  };
  const appearance = (el) => {
    const label = el.closest('label');
    const around = label === null ? el : label;
    return [el, around].map((one) => looks.map((name) => win.getComputedStyle(one)[name]).join('|')).join('#');
  };
  const stopOf = (el) => {
    el.blur();
    const before = appearance(el);
    el.focus({ preventScroll: true });
    const after = appearance(el);
    el.blur();
    return { name: nameOf(el), indicator: before !== after };
  };

  const layout = () => ({
    page: { width: doc.documentElement.scrollWidth, window: win.innerWidth },
    wide: [...doc.querySelectorAll('main,[role="main"],[role="dialog"]')]
      .filter((el) => shown(el) && el.scrollWidth > el.clientWidth + 1)
      .map(boxName),
    fonts: [...doc.fonts]
      .filter((face) => face.status === 'error')
      .map((face) => face.family.replace(/["']/g, '')),
    controls: [...doc.querySelectorAll(controlSelector)]
      .filter((el) => shown(el) && !el.disabled)
      .map((el) => ({ name: nameOf(el), ...areaOf(el), cut: cutTexts(el) })),
  });
  const stops = () => {
    const still = doc.createElement('style');
    still.textContent = '*,*::before,*::after{transition:none!important;animation:none!important}';
    doc.head.append(still);
    const found = [];
    for (const el of doc.querySelectorAll(focusSelector)) {
      if (el.isConnected && el.tabIndex >= 0 && !el.disabled && shown(el)) {
        found.push(stopOf(el));
      }
    }
    still.remove();
    return found;
  };

  return { ...layout(), stops: stops() };
}

/** Runs axe (WCAG 2.2 AA) on the page and returns the violated rules, one element each. */
export async function audit(doc) {
  const tags = ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa'];
  const result = await doc.defaultView.axe.run(doc, {
    runOnly: { type: 'tag', values: tags },
    resultTypes: ['violations'],
  });
  return result.violations.map((rule) => ({
    id: rule.id,
    count: rule.nodes.length,
    html: rule.nodes[0].html,
  }));
}
