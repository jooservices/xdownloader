import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import {
  axeFaults,
  capped,
  cutFaults,
  fault,
  focusFaults,
  fontFaults,
  formatFault,
  formatNote,
  outsideFaults,
  scrollFaults,
  touchFaults,
} from './faults.mjs';

const phone = [390, 844, 'light', 'vi'];
const small = [360, 740, 'dark', 'en'];
const tablet = [820, 1000, 'light', 'vi'];
const desktop = [1440, 900, 'light', 'vi'];

describe('faults', () => {
  it('has a kind and a text', () => {
    assert.deepEqual(fault('cut', 'x'), { kind: 'cut', text: 'x' });
  });

  it('finds a page that scrolls sideways', () => {
    assert.deepEqual(scrollFaults({ page: { width: 412, window: 390 }, wide: [] }), [
      fault('scroll', 'the page is 412 px wide in a window of 390 px'),
    ]);
  });

  it('finds a box that is wider than itself', () => {
    assert.deepEqual(scrollFaults({ page: { width: 390, window: 390 }, wide: ['main', 'Add link'] }), [
      fault('scroll', '"main" scrolls sideways inside its box'),
      fault('scroll', '"Add link" scrolls sideways inside its box'),
    ]);
  });

  it('finds nothing in a page that fits', () => {
    assert.deepEqual(scrollFaults({ page: { width: 390, window: 390 }, wide: [] }), []);
  });

  it('names the cut text of every control', () => {
    const controls = [
      { name: 'a', width: 90, height: 48, cut: ['Tải về tệp này'] },
      { name: 'b', width: 90, height: 48, cut: [] },
      { name: 'c', width: 90, height: 48, cut: ['One', 'Two'] },
    ];
    assert.deepEqual(cutFaults({ controls }), [
      fault('cut', 'cut text "Tải về tệp này"'),
      fault('cut', 'cut text "One"'),
      fault('cut', 'cut text "Two"'),
    ]);
  });

  it('wants 44 px in width and height on a phone', () => {
    const controls = [
      { name: 'wide', width: 120, height: 43.4, cut: [] },
      { name: 'tall', width: 20, height: 60, cut: [] },
      { name: 'fine', width: 43.6, height: 44, cut: [] },
    ];
    assert.deepEqual(touchFaults({ controls }, phone), [
      fault('touch', 'touch area 120x43 px, 44 needed: "wide"'),
      fault('touch', 'touch area 20x60 px, 44 needed: "tall"'),
    ]);
    assert.equal(touchFaults({ controls }, small).length, 2);
  });

  it('does not ask for touch areas on a tablet or a computer', () => {
    const controls = [{ name: 'tiny', width: 10, height: 10, cut: [] }];
    assert.deepEqual(touchFaults({ controls }, tablet), []);
    assert.deepEqual(touchFaults({ controls }, desktop), []);
  });

  it('names a font that did not load', () => {
    assert.deepEqual(fontFaults({ fonts: ['IBM Plex Sans'] }), [fault('font', 'font not loaded: IBM Plex Sans')]);
  });

  it('names a rule of axe with the number of elements and the first one', () => {
    const violations = [{ id: 'color-contrast', count: 3, html: '<p\n   class="x">Pale</p>' }];
    assert.deepEqual(axeFaults(violations), [fault('axe', 'axe color-contrast x3: <p class="x">Pale</p>')]);
  });

  it('cuts a long element of axe', () => {
    const [item] = axeFaults([{ id: 'x', count: 1, html: `<p>${'a'.repeat(300)}</p>` }]);
    assert.equal(item.text.length, 'axe x x1: '.length + 120);
  });

  it('names the controls where the focus is not visible', () => {
    const stops = [
      { name: 'Quiet', indicator: false },
      { name: 'OK', indicator: true },
    ];
    assert.deepEqual(focusFaults({ stops }), [fault('focus', 'focus not visible on "Quiet"')]);
  });

  it('names every other site the page asked, once and in order', () => {
    assert.deepEqual(outsideFaults(new Set(['https://b.example', 'https://a.example'])), [
      fault('outside', 'blocked a request to https://a.example'),
      fault('outside', 'blocked a request to https://b.example'),
    ]);
  });

  it('keeps the first faults of a kind and counts the rest', () => {
    const many = Array.from({ length: 5 }, (_, index) => fault('touch', `t${index}`));
    const other = [fault('cut', 'c0')];
    assert.deepEqual(capped([...many, ...other], 3), [
      fault('touch', 't0'),
      fault('touch', 't1'),
      fault('touch', 't2'),
      fault('cut', 'c0'),
      fault('touch', '... and 2 more'),
    ]);
  });

  it('keeps all faults up to the default limit of eight', () => {
    const eight = Array.from({ length: 8 }, (_, index) => fault('axe', `a${index}`));
    assert.equal(capped(eight).length, 8);
    assert.equal(capped([...eight, fault('axe', 'a8')]).length, 9);
  });

  it('writes a fault with view, size, theme and language', () => {
    assert.equal(
      formatFault({ code: 'V13' }, small, fault('cut', 'cut text "Lưu"')),
      'V13 360x740 dark en: cut text "Lưu"',
    );
  });

  it('writes a note with its view', () => {
    assert.equal(formatNote({ code: 'V13' }, fault('note', 'no picture V13-phone.png, not compared')), 'V13: no picture V13-phone.png, not compared');
  });
});
