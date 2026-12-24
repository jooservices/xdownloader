import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { audit, inspect } from './probe.mjs';

// A page of made-up elements: the sizes are what the browser would measure.
const QUIET = {
  visibility: 'visible',
  overflowX: 'visible',
  overflowY: 'visible',
  outlineStyle: 'none',
  outlineWidth: '0px',
  outlineColor: 'black',
  boxShadow: 'none',
  borderTopColor: 'black',
  borderRightColor: 'black',
  borderBottomColor: 'black',
  borderLeftColor: 'black',
  backgroundColor: 'white',
  color: 'black',
  textDecorationLine: 'none',
};

function element(options = {}) {
  const settings = { tag: 'div', text: '', width: 100, height: 50, style: {}, onFocus: {}, attrs: {}, children: [], label: null, follows: null, ...options };
  const { tag, text, width, height, style, onFocus, attrs, children, label, follows } = settings;
  const own = options.own ?? text !== '';
  const { tag: _t, text: _x, own: _o, width: _w, height: _h, style: _s, onFocus: _f, attrs: _a, children: _c, label: _l, follows: _fo, ...rest } = options;
  const node = {
    tagName: tag.toUpperCase(),
    textContent: text,
    scrollWidth: width,
    clientWidth: width,
    scrollHeight: height,
    clientHeight: height,
    tabIndex: 0,
    disabled: false,
    isConnected: true,
    focused: false,
    childNodes: [
      ...(own ? [{ nodeType: 3, nodeValue: ` ${text} ` }] : []),
      { nodeType: 3, nodeValue: '  ' },
      ...children.map(() => ({ nodeType: 1 })),
    ],
    getAttribute: (name) => attrs[name] ?? null,
    getBoundingClientRect: () => ({ width, height }),
    querySelectorAll: () => children.flatMap((child) => [child, ...child.querySelectorAll('*')]),
    closest: () => label,
    focus() {
      this.focused = true;
    },
    blur() {
      this.focused = false;
    },
    computed() {
      const on = follows === null ? this.focused : follows.focused;
      return { ...QUIET, ...style, ...(on ? onFocus : {}) };
    },
    ...rest,
  };
  return node;
}

function page({ controls = [], mains = [], focusables = controls, fonts = [], width = 390, scrollWidth = 390 } = {}) {
  const added = [];
  const doc = {
    defaultView: { innerWidth: width, getComputedStyle: (node) => node.computed() },
    documentElement: { scrollWidth },
    fonts,
    head: { append: (node) => added.push(node) },
    createElement: () => ({
      textContent: '',
      removed: false,
      remove() {
        this.removed = true;
      },
    }),
    querySelectorAll: (selector) => {
      if (selector.startsWith('main')) {
        return mains;
      }
      return selector.startsWith('button') ? controls : focusables;
    },
  };
  return { doc, added };
}

describe('inspect: the layout', () => {
  it('reads the width of the page and of the window', () => {
    const { doc } = page({ width: 390, scrollWidth: 412 });
    assert.deepEqual(inspect(doc).page, { width: 412, window: 390 });
  });

  it('names the boxes that are wider than themselves', () => {
    const labelled = element({ tag: 'section', width: 300, attrs: { 'aria-label': 'Add link', role: 'dialog' }, scrollWidth: 340 });
    const roled = element({ tag: 'div', width: 300, attrs: { role: 'dialog' }, scrollWidth: 340 });
    const plain = element({ tag: 'main', width: 300, scrollWidth: 340 });
    const narrow = element({ tag: 'main', width: 300, scrollWidth: 301 });
    const hidden = element({ tag: 'main', width: 300, scrollWidth: 340, style: { visibility: 'hidden' } });
    const { doc } = page({ mains: [labelled, roled, plain, narrow, hidden] });
    assert.deepEqual(inspect(doc).wide, ['Add link', 'dialog', 'main']);
  });

  it('names the fonts that failed, without quotes', () => {
    const fonts = [
      { status: 'error', family: '"Broken"' },
      { status: 'loaded', family: 'Fine' },
      { status: 'error', family: "'Other Font'" },
    ];
    assert.deepEqual(inspect(page({ fonts }).doc).fonts, ['Broken', 'Other Font']);
  });

  it('measures the controls that are shown and enabled', () => {
    const controls = [
      element({ tag: 'button', text: '  Tải   về \n', width: 120, height: 48 }),
      element({ tag: 'button', text: 'Text', width: 90, height: 40, attrs: { 'aria-label': 'Close' } }),
      element({ tag: 'input', width: 60, height: 44 }),
      element({ tag: 'button', text: 'Off', disabled: true }),
      element({ tag: 'button', text: 'Hidden', style: { visibility: 'hidden' } }),
      element({ tag: 'button', text: 'Thin', width: 1 }),
      element({ tag: 'button', text: 'Flat', height: 1 }),
    ];
    const found = inspect(page({ controls, focusables: [] }).doc).controls;
    assert.deepEqual(found, [
      { name: 'Tải về', width: 120, height: 48, cut: [] },
      { name: 'Close', width: 90, height: 40, cut: [] },
      { name: 'input', width: 60, height: 44, cut: [] },
    ]);
  });

  it('cuts a long name to 60 characters', () => {
    const controls = [element({ tag: 'button', text: 'x'.repeat(100) })];
    assert.equal(inspect(page({ controls, focusables: [] }).doc).controls[0].name.length, 60);
  });

  it('measures a control inside a label by the label', () => {
    const label = element({ tag: 'label', width: 200, height: 48 });
    const controls = [element({ tag: 'input', width: 20, height: 20, label })];
    const [found] = inspect(page({ controls, focusables: [] }).doc).controls;
    assert.deepEqual([found.width, found.height], [200, 48]);
  });

  it('finds text that is cut sideways or downwards, in the control or in what it holds', () => {
    const sideways = element({ tag: 'span', text: 'Tải về tệp này', width: 48, scrollWidth: 120, style: { overflowX: 'hidden' } });
    const holder = element({ tag: 'button', text: '', own: false, width: 100, children: [sideways] });
    const itself = element({ tag: 'button', text: 'Lưu lại', width: 50, scrollWidth: 90, style: { overflowX: 'clip' } });
    const lines = element({ tag: 'button', text: 'Hai dòng', height: 20, scrollHeight: 40, style: { overflowY: 'hidden' } });
    const found = inspect(page({ controls: [holder, itself, lines], focusables: [] }).doc).controls;
    assert.deepEqual(found.map((control) => control.cut), [['Tải về tệp này'], ['Lưu lại'], ['Hai dòng']]);
  });

  it('does not call text cut when it is not', () => {
    const overflowing = element({ tag: 'button', text: 'Long', width: 50, scrollWidth: 90 });
    const fits = element({ tag: 'button', text: 'Fits', width: 50, scrollWidth: 51, style: { overflowX: 'hidden' } });
    const highFits = element({ tag: 'button', text: 'High', height: 20, scrollHeight: 21, style: { overflowY: 'hidden' } });
    const emptyBox = element({ tag: 'button', text: '', own: false, width: 50, scrollWidth: 90, style: { overflowX: 'hidden' } });
    const hiddenButWide = element({ tag: 'button', text: 'Open', width: 100, scrollWidth: 100, style: { overflowX: 'hidden', overflowY: 'hidden' } });
    const found = inspect(page({ controls: [overflowing, fits, highFits, emptyBox, hiddenButWide], focusables: [] }).doc).controls;
    assert.deepEqual(found.map((control) => control.cut), [[], [], [], [], []]);
  });
});

describe('inspect: the focus', () => {
  const ring = { outlineStyle: 'solid', outlineWidth: '2px' };

  it('says whether the control looks different when it has the focus', () => {
    const shows = element({ tag: 'button', text: 'Shows', onFocus: ring });
    const quiet = element({ tag: 'button', text: 'Quiet' });
    const { doc } = page({ controls: [], focusables: [shows, quiet] });
    assert.deepEqual(inspect(doc).stops, [
      { name: 'Shows', indicator: true },
      { name: 'Quiet', indicator: false },
    ]);
  });

  it('leaves no control focused', () => {
    const shows = element({ tag: 'button', text: 'Shows', onFocus: ring });
    inspect(page({ focusables: [shows] }).doc);
    assert.equal(shows.focused, false);
  });

  it('counts a change of the label around the control', () => {
    const input = element({ tag: 'input', text: '' });
    const label = element({ tag: 'label', follows: input, onFocus: { boxShadow: '0 0 0 2px blue' } });
    input.closest = () => label;
    assert.deepEqual(inspect(page({ focusables: [input] }).doc).stops, [{ name: 'input', indicator: true }]);
  });

  it('skips controls that the keyboard does not reach or that are not there', () => {
    const skipped = [
      element({ tag: 'button', text: 'Off', disabled: true }),
      element({ tag: 'button', text: 'Minus', tabIndex: -1 }),
      element({ tag: 'button', text: 'Gone', isConnected: false }),
      element({ tag: 'button', text: 'Hidden', style: { visibility: 'hidden' } }),
    ];
    assert.deepEqual(inspect(page({ focusables: skipped }).doc).stops, []);
  });

  it('stops animations while it looks and puts them back', () => {
    const { doc, added } = page({ focusables: [] });
    inspect(doc);
    assert.equal(added.length, 1);
    assert.match(added[0].textContent, /transition:none!important/);
    assert.equal(added[0].removed, true);
  });
});

describe('audit', () => {
  it('asks axe for the rules of WCAG 2.2 AA and returns one element of each violation', async () => {
    const calls = [];
    const doc = {
      defaultView: {
        axe: {
          run: async (context, options) => {
            calls.push([context, options]);
            return {
              violations: [
                { id: 'color-contrast', nodes: [{ html: '<p>a</p>' }, { html: '<p>b</p>' }] },
                { id: 'image-alt', nodes: [{ html: '<img>' }] },
              ],
            };
          },
        },
      },
    };
    assert.deepEqual(await audit(doc), [
      { id: 'color-contrast', count: 2, html: '<p>a</p>' },
      { id: 'image-alt', count: 1, html: '<img>' },
    ]);
    assert.equal(calls[0][0], doc);
    assert.deepEqual(calls[0][1], {
      runOnly: { type: 'tag', values: ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa'] },
      resultTypes: ['violations'],
    });
  });
});
