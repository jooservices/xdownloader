"use strict";

const assert = require("node:assert/strict");
const path = require("node:path");
const test = require("node:test");
const { ESLint } = require("eslint");
const tseslint = require("typescript-eslint");
const layers = require("./index.js");

const VIEW = "web/views/downloads/DownloadsView.tsx";
const BLOCK = "web/blocks/Row.tsx";
const API = "web/api-client/client.ts";
const DATA = "web/data/downloads.ts";
const TOKENS = "web/design/tokens.css";

function ruleConfig(filename) {
  const css = filename.endsWith(".css");
  return {
    files: ["**/*.{ts,tsx,js,css}"],
    plugins: { layers },
    languageOptions: css
      ? { parser: layers.cssParser }
      : {
          parser: tseslint.parser,
          sourceType: "module",
          parserOptions: { ecmaFeatures: { jsx: true } },
        },
    rules: css
      ? { "layers/no-colour": "error" }
      : {
          "layers/import": "error",
          "layers/no-network": "error",
          "layers/no-colour": "error",
        },
  };
}

async function lint(code, filename) {
  const eslint = new ESLint({
    overrideConfigFile: true,
    overrideConfig: [ruleConfig(filename)],
  });
  const [result] = await eslint.lintText(code, {
    filePath: path.resolve(filename),
  });
  const fatal = result.messages.find(
    (message) => message.fatal === true || message.ruleId === null,
  );
  if (fatal !== undefined) {
    throw new Error(`${filename}: ${fatal.message}`);
  }
  return result.messages;
}

function hits(messages) {
  return messages.map((message) => [message.ruleId, message.line]);
}

async function assertBad(cases, ruleId) {
  for (const [code, filename, line] of cases) {
    const messages = await lint(code, filename);
    assert.deepEqual(hits(messages), [[ruleId, line]], code);
  }
}

async function assertGood(cases) {
  for (const [code, filename] of cases) {
    assert.deepEqual(hits(await lint(code, filename)), [], code);
  }
}

test("AC1 no-network reports fetch in a view", async () => {
  const messages = await lint("fetch('/api/v1/downloads')", VIEW);
  assert.deepEqual(hits(messages), [["layers/no-network", 1]]);
});

test("AC2 no-colour reports a colour in a view", async () => {
  const code = "const view = <span style={{ color: '#ff0000' }} />;";
  const messages = await lint(code, VIEW);
  assert.deepEqual(hits(messages), [["layers/no-colour", 1]]);
});

test("AC3 import reports a block that imports a view", async () => {
  const code =
    "import { DownloadsView } from '../../views/downloads/DownloadsView'";
  const messages = await lint(code, BLOCK);
  assert.deepEqual(hits(messages), [["layers/import", 1]]);
});

test("AC4 web lint reports nothing", async () => {
  const root = path.resolve(__dirname, "../..");
  const eslint = new ESLint({ cwd: root });
  const results = await eslint.lintFiles(["web"]);
  const messages = results.flatMap((result) =>
    result.messages.map(
      (message) => `${result.filePath}:${message.line} ${message.message}`,
    ),
  );
  assert.deepEqual(messages, []);
});

test("web eslint config runs the layer rules", async () => {
  const root = path.resolve(__dirname, "../..");
  const eslint = new ESLint({ cwd: root });
  const cases = [
    ["fetch('/api/v1/downloads')", "web/views/downloads/DownloadsView.tsx", "layers/no-network"],
    ["const view = <span style={{ color: '#ff0000' }} />;", "web/views/downloads/DownloadsView.tsx", "layers/no-colour"],
    ["import { DownloadsView } from '../../views/downloads/DownloadsView'", "web/blocks/Row.tsx", "layers/import"],
    ["a { color: #ff0000; }", "web/blocks/row.css", "layers/no-colour"],
  ];
  for (const [code, filename, ruleId] of cases) {
    const [result] = await eslint.lintText(code, {
      filePath: path.join(root, filename),
    });
    assert.deepEqual(hits(result.messages), [[ruleId, 1]], filename);
  }
});

test("no-network rejects network access outside api-client and data", async () => {
  await assertBad(
    [
      ["const ready = true\nfetch('/api/v1/downloads')", VIEW, 2],
      ["window.fetch('/api/v1/downloads')", "web/blocks/Row.tsx", 1],
      ["window?.fetch('/api/v1/downloads')", "web/app-web/main.tsx", 1],
      ["(window?.fetch)('/api/v1/downloads')", "web/app-web/main.tsx", 1],
      ["(0, fetch)('/api/v1/downloads')", "web/extension/background.ts", 1],
      ['window["fetch"]("/api/v1/downloads")', "web/design/theme.ts", 1],
      ["new EventSource('/events')", VIEW, 1],
      ["EventSource('/events')", "web/tools/index.ts", 1],
      ["new XMLHttpRequest()", "web/app-web/main.tsx", 1],
      ["new WebSocket('ws://localhost')", "web/extension/background.ts", 1],
      ["import { invoke } from '@tauri-apps/api/core'", VIEW, 1],
      ["import { invoke } from 'tauri'", "web/blocks/Row.tsx", 1],
      ["import { invoke } from 'tauri/api'", "web/design/theme.ts", 1],
      ["window.__TAURI__.core.invoke('list')", VIEW, 1],
      ["__TAURI_INTERNALS__.invoke('list')", VIEW, 1],
      ['window["__TAURI__"].invoke("list")', VIEW, 1],
      ["fetch('/api/v1/downloads')", "web\\views\\downloads\\DownloadsView.tsx", 1],
    ],
    "layers/no-network",
  );
});

test("no-network allows network access in api-client and data", async () => {
  await assertGood([
    ["fetch('/api/v1/downloads')", API],
    ["new EventSource('/events')", API],
    ["new XMLHttpRequest()", DATA],
    ["new WebSocket('ws://localhost')", DATA],
    ["import { invoke } from '@tauri-apps/api/core'", API],
    ["window.__TAURI__.core.invoke('list')", DATA],
    ["const label = 'fetch'", VIEW],
    ["read(1)", VIEW],
    ["class Box { read() { return this.#id(); } }", VIEW],
    ["const name = 'fetch'\nwindow[name]()", VIEW],
    ["window[1]()", VIEW],
    ["read()()", VIEW],
    ["import React from 'react'", VIEW],
  ]);
});

test("no-colour rejects colours outside web/design/tokens.css", async () => {
  await assertBad(
    [
      ["const color = '#abc'", "web/blocks/Row.tsx", 1],
      ["const color = '#abc'", "web/api-client/client.ts", 1],
      ["const color = '#abcd'", "web/app-web/main.tsx", 1],
      ["const color = '#ff0000ff'", "web/extension/background.ts", 1],
      ["const color = '  #FF0000  '", "web/design/theme.ts", 1],
      ["const color = 'red'", VIEW, 1],
      ["const color = ' White '", VIEW, 1],
      ["const color = 'rebeccapurple'", VIEW, 1],
      ["const color = 'transparent'", VIEW, 1],
      ["const color = 'currentColor'", VIEW, 1],
      ["const color = 'rgb(1, 2, 3)'", VIEW, 1],
      ["const color = 'hsl(0 0% 0%)'", VIEW, 1],
      ["const color = 'oklch(0.5 0.2 30)'", VIEW, 1],
      ["const color = 'rgba(1, 2, 3, 0.5)'", VIEW, 1],
      ["const color = 'hsla(0, 0%, 0%, 0.5)'", VIEW, 1],
      ["const color = 'oklcha(0.5 0.2 30 / 0.5)'", VIEW, 1],
      ["const color = 'RGB(1, 2, 3)'", VIEW, 1],
      ["rgb(1, 2, 3)", VIEW, 1],
      ["hsl(0, 0, 0)", "web/blocks/Row.tsx", 1],
      ["oklch(0.5, 0.2, 30)", "web/app-web/main.tsx", 1],
      ["rgba(1, 2, 3, 0.5)", VIEW, 1],
      ["hsla(0, 0, 0, 0.5)", VIEW, 1],
      ["oklcha(0.5, 0.2, 30, 0.5)", VIEW, 1],
      ["RGB(1, 2, 3)", VIEW, 1],
      ["const color = `#abc`", VIEW, 1],
      ["const ready = true\nconst color = '#ff0000'", VIEW, 2],
    ],
    "layers/no-colour",
  );
});

test("no-colour allows tokens and non-colours", async () => {
  await assertGood([
    ["const view = <span style={{ color: '#ff0000' }} />;", TOKENS],
    ["a { color: #ff0000; background: red; }", TOKENS],
    ["const label = 'redirect'", VIEW],
    ["const id = '#abcde'", VIEW],
    ["const name = 'rgb'", VIEW],
    ["const n = 1", VIEW],
    ["const color = `#${name}`", VIEW],
    ["a { color: #abcde; }", "web/views/page.css"],
    [".redirect { width: 1px; }", "web/views/page.css"],
    [".red-row { width: 1px; }", "web/blocks/row.css"],
    ["", "web/views/empty.css"],
  ]);
});

test("no-colour reports css colours and skips comments", async () => {
  const code = "/* #ff0000 red */\na { color: #0f0; background: rgb(0, 0, 0); border-color: red; }";
  const messages = await lint(code, "web/views/page.css");
  assert.deepEqual(hits(messages), [
    ["layers/no-colour", 2],
    ["layers/no-colour", 2],
    ["layers/no-colour", 2],
  ]);
});

test("import rejects a higher layer and incomparable layers", async () => {
  await assertBad(
    [
      ["\nimport { DownloadsView } from '../../views/downloads/DownloadsView'", BLOCK, 2],
      ["import { Page } from '../views/Page'", BLOCK, 1],
      ["import { Row } from '../blocks/Row'", "web/design/theme.ts", 1],
      ["import { client } from '../api-client/client'", BLOCK, 1],
      ["import { load } from '../data/downloads'", BLOCK, 1],
      ["import { Page } from '../views/Page'", DATA, 1],
      ["import { load } from '../data/downloads'", API, 1],
      ["import { ext } from '../extension/background'", "web/app-web/main.tsx", 1],
      ["import { app } from '../app-web/main'", "web/extension/background.ts", 1],
      ["export { DownloadsView } from '../../views/downloads/DownloadsView'", BLOCK, 1],
      ["export * from '../../views/downloads/DownloadsView'", BLOCK, 1],
      ["import('../../views/downloads/DownloadsView')", BLOCK, 1],
      ["import { Page } from 'web/views/Page'", BLOCK, 1],
      ["import { Page } from '../views/Page'", "web/tools/index.ts", 1],
    ],
    "layers/import",
  );
});

test("import allows the same layer, a lower layer, and packages", async () => {
  await assertGood([
    ["import { Row } from '../../blocks/Row'", VIEW],
    ["import { token } from '../../design/tokens.css'", VIEW],
    ["import { load } from '../../data/downloads'", VIEW],
    ["import { client } from '../../api-client/client'", VIEW],
    ["import { client } from '../api-client/client'", DATA],
    ["import { token } from '../design/tokens.css'", BLOCK],
    ["import { Page } from '../views/Page'", "web/app-web/main.tsx"],
    ["import { Page } from '../views/Page'", "web/extension/background.ts"],
    ["import { Row } from './OtherRow'", BLOCK],
    ["import React from 'react'", VIEW],
    ["import React from 'react'", "web/tools/index.ts"],
    ["export const ready = true", BLOCK],
    ["import(name)", BLOCK],
    ["import(1)", BLOCK],
    ["import meta from '../../package.json'", BLOCK],
    ["import { label } from './label'", "web/tools/index.ts"],
    ["import { Row } from './Row'", "Row.tsx"],
  ]);
});
