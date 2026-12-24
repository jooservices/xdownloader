// Small pages that stand in for the views of the real app. They are served on 127.0.0.1 only.

const STYLE = `
html{color-scheme:light dark}
body{margin:0;font:18px/1.5 sans-serif;background:#fff;color:#111}
main{padding:16px}
button{min-width:48px;min-height:48px;padding:0 16px;font:inherit;color:#111;background:#fff;border:2px solid #111;border-radius:8px}
.big{display:block;width:min(900px,100%);height:500px;color:#fff;background:#000}
@media (prefers-color-scheme:dark){
body{background:#111;color:#f5f5f5}
button{color:#f5f5f5;background:#222;border-color:#f5f5f5}
}
`;

export function page({ title = 'Fixture', style = '', body = '' } = {}) {
  return [
    '<!doctype html><html lang="vi"><head><meta charset="utf-8">',
    '<meta name="viewport" content="width=device-width,initial-scale=1">',
    `<title>${title}</title><style>${STYLE}${style}</style></head>`,
    `<body><main><h1>${title}</h1>${body}</main></body></html>`,
  ].join('');
}

/** The approved look of V13: one big button. */
export function approved() {
  return page({ title: 'Danh sách tải', body: '<button class="big">Tải về</button>' });
}

/** V13 after a change: on a computer the button is 20 px to the right. */
export function moved() {
  return page({
    title: 'Danh sách tải',
    style: '@media (min-width:1000px){.big{margin-left:20px}}',
    body: '<button class="big">Tải về</button>',
  });
}

/** A button whose label is cut at 360 px and only there. */
export function cut() {
  return page({
    title: 'Cắt chữ',
    style:
      '@media (max-width:360px){.cut{width:80px;overflow:hidden;white-space:nowrap;text-overflow:ellipsis}}',
    body: '<button class="cut">Tải về tệp này</button>',
  });
}

export function plain() {
  return page({ title: 'Đơn giản', body: '<button>OK</button>' });
}

const EMPTY_IMAGE = 'data:image/gif;base64,R0lGODlhAQABAAAAACw=';

/** One page with a fault of every kind the script looks for. */
export function faulty() {
  return page({
    title: 'Nhiều lỗi',
    style: [
      '@font-face{font-family:Broken;src:url(/missing.woff2)}',
      'body{font-family:Broken,sans-serif}',
      '.wide{width:2000px;height:20px;background:#ccc}',
      '.tiny{min-width:0;min-height:0;width:30px;height:30px;padding:0}',
      '.quiet{outline:none}',
      '.pale{color:#bbb;background:#fff}',
    ].join(''),
    body: [
      '<link rel="stylesheet" href="https://fonts.example.invalid/css">',
      `<img src="${EMPTY_IMAGE}">`,
      '<div class="wide"></div>',
      '<button class="tiny">x</button>',
      '<button class="quiet">Quiet</button>',
      '<p class="pale">Pale text</p>',
    ].join(''),
  });
}
