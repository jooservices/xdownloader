"use strict";

const path = require("node:path");

// api-client < data < views < app-web, extension. design < blocks < views.
const DIRECTLY_BELOW = {
  "api-client": [],
  data: ["api-client"],
  views: ["data", "blocks"],
  "app-web": ["views"],
  extension: ["views"],
  design: [],
  blocks: ["design"],
};

const LAYER_NAMES = Object.keys(DIRECTLY_BELOW);
const LAYER_IN_WEB = new RegExp(
  `(?:^|/)web/(${LAYER_NAMES.join("|")})(?=/|$)`,
  "g",
);
const LAYER_SEGMENT = new RegExp(
  `(?:^|/)(${LAYER_NAMES.join("|")})(?=/|$)`,
);

const NETWORK_LAYERS = new Set(["api-client", "data"]);
const NETWORK_CALLS = new Set([
  "fetch",
  "EventSource",
  "XMLHttpRequest",
  "WebSocket",
]);
const TAURI_GLOBALS = new Set(["__TAURI__", "__TAURI_INTERNALS__"]);
const COLOUR_FUNCTIONS = new Set([
  "rgb",
  "rgba",
  "hsl",
  "hsla",
  "oklch",
  "oklcha",
]);

const HEX_COLOUR =
  /^#(?:[0-9a-fA-F]{8}|[0-9a-fA-F]{6}|[0-9a-fA-F]{4}|[0-9a-fA-F]{3})$/;
const COLOUR_FUNCTION_TEXT = /^(?:rgba?|hsla?|oklcha?)\(\s*[^)]*\)$/i;
const HEX_IN_TEXT =
  /#(?:[0-9a-fA-F]{8}|[0-9a-fA-F]{6}|[0-9a-fA-F]{4}|[0-9a-fA-F]{3})\b/g;
const FUNCTION_IN_TEXT = /\b(?:rgba?|hsla?|oklcha?)\s*\(/gi;

const NAMED_COLOURS = new Set([
  "aliceblue",
  "antiquewhite",
  "aqua",
  "aquamarine",
  "azure",
  "beige",
  "bisque",
  "black",
  "blanchedalmond",
  "blue",
  "blueviolet",
  "brown",
  "burlywood",
  "cadetblue",
  "chartreuse",
  "chocolate",
  "coral",
  "cornflowerblue",
  "cornsilk",
  "crimson",
  "cyan",
  "darkblue",
  "darkcyan",
  "darkgoldenrod",
  "darkgray",
  "darkgreen",
  "darkgrey",
  "darkkhaki",
  "darkmagenta",
  "darkolivegreen",
  "darkorange",
  "darkorchid",
  "darkred",
  "darksalmon",
  "darkseagreen",
  "darkslateblue",
  "darkslategray",
  "darkslategrey",
  "darkturquoise",
  "darkviolet",
  "deeppink",
  "deepskyblue",
  "dimgray",
  "dimgrey",
  "dodgerblue",
  "firebrick",
  "floralwhite",
  "forestgreen",
  "fuchsia",
  "gainsboro",
  "ghostwhite",
  "gold",
  "goldenrod",
  "gray",
  "green",
  "greenyellow",
  "grey",
  "honeydew",
  "hotpink",
  "indianred",
  "indigo",
  "ivory",
  "khaki",
  "lavender",
  "lavenderblush",
  "lawngreen",
  "lemonchiffon",
  "lightblue",
  "lightcoral",
  "lightcyan",
  "lightgoldenrodyellow",
  "lightgray",
  "lightgreen",
  "lightgrey",
  "lightpink",
  "lightsalmon",
  "lightseagreen",
  "lightskyblue",
  "lightslategray",
  "lightslategrey",
  "lightsteelblue",
  "lightyellow",
  "lime",
  "limegreen",
  "linen",
  "magenta",
  "maroon",
  "mediumaquamarine",
  "mediumblue",
  "mediumorchid",
  "mediumpurple",
  "mediumseagreen",
  "mediumslateblue",
  "mediumspringgreen",
  "mediumturquoise",
  "mediumvioletred",
  "midnightblue",
  "mintcream",
  "mistyrose",
  "moccasin",
  "navajowhite",
  "navy",
  "oldlace",
  "olive",
  "olivedrab",
  "orange",
  "orangered",
  "orchid",
  "palegoldenrod",
  "palegreen",
  "paleturquoise",
  "palevioletred",
  "papayawhip",
  "peachpuff",
  "peru",
  "pink",
  "plum",
  "powderblue",
  "purple",
  "rebeccapurple",
  "red",
  "rosybrown",
  "royalblue",
  "saddlebrown",
  "salmon",
  "sandybrown",
  "seagreen",
  "seashell",
  "sienna",
  "silver",
  "skyblue",
  "slateblue",
  "slategray",
  "slategrey",
  "snow",
  "springgreen",
  "steelblue",
  "tan",
  "teal",
  "thistle",
  "tomato",
  "transparent",
  "turquoise",
  "violet",
  "wheat",
  "white",
  "whitesmoke",
  "yellow",
  "yellowgreen",
  "currentcolor",
]);

const NAMED_IN_TEXT = new RegExp(
  `(?:^|(?<=[:\\s,/"'(]))(?:${namedSource()})(?=$|[\\s,;/)!'"\\n])`,
  "gi",
);

function namedSource() {
  return [...NAMED_COLOURS].sort(byLength).join("|");
}

function byLength(left, right) {
  return right.length - left.length;
}

function slash(value) {
  return value.replaceAll("\\", "/");
}

function layerOf(filePath) {
  const text = slash(filePath);
  LAYER_IN_WEB.lastIndex = 0;
  let found = null;
  for (const match of text.matchAll(LAYER_IN_WEB)) {
    found = match[1];
  }
  return found;
}

function isTokensFile(filename) {
  return `/${slash(filename)}`.endsWith("/web/design/tokens.css");
}

function isCss(filename) {
  return slash(filename).endsWith(".css");
}

function allowsNetwork(filename) {
  return NETWORK_LAYERS.has(layerOf(filename));
}

function isBelow(target, source) {
  const pending = [source];
  while (pending.length > 0) {
    const current = pending.pop();
    if (reaches(pending, current, target)) {
      return true;
    }
  }
  return false;
}

function reaches(pending, current, target) {
  for (const name of DIRECTLY_BELOW[current]) {
    if (name === target) {
      return true;
    }
    pending.push(name);
  }
  return false;
}

function allowsImport(sourceLayer, targetLayer) {
  if (targetLayer === null) {
    return true;
  }
  if (sourceLayer === null) {
    return false;
  }
  if (sourceLayer === targetLayer) {
    return true;
  }
  return isBelow(targetLayer, sourceLayer);
}

function resolveSpecifier(filePath, specifier) {
  const spec = slash(specifier);
  if (!spec.startsWith(".")) {
    return spec;
  }
  const directory = path.posix.dirname(slash(filePath));
  return path.posix.normalize(`${directory}/${spec}`);
}

function layerFromSpecifier(specifier) {
  const match = slash(specifier).match(LAYER_SEGMENT);
  if (match === null) {
    return null;
  }
  return match[1];
}

function targetLayer(filePath, specifier) {
  const resolved = resolveSpecifier(filePath, specifier);
  const resolvedLayer = layerOf(resolved);
  if (resolvedLayer !== null) {
    return resolvedLayer;
  }
  if (!slash(specifier).startsWith(".")) {
    return null;
  }
  return layerFromSpecifier(specifier);
}

function checkImport(context, node, specifier) {
  const sourceLayer = layerOf(context.filename);
  const imported = targetLayer(context.filename, specifier);
  if (allowsImport(sourceLayer, imported)) {
    return;
  }
  context.report({
    node,
    messageId: "import",
    data: { source: sourceLayer ?? "outside", target: imported },
  });
}

function unwrapCallee(node) {
  if (node.type === "ChainExpression") {
    return unwrapCallee(node.expression);
  }
  if (node.type === "SequenceExpression") {
    return unwrapCallee(node.expressions[node.expressions.length - 1]);
  }
  return node;
}

function propertyName(node) {
  if (!node.computed && node.property.type === "Identifier") {
    return node.property.name;
  }
  if (
    node.computed &&
    node.property.type === "Literal" &&
    typeof node.property.value === "string"
  ) {
    return node.property.value;
  }
  return null;
}

function namedCallee(node) {
  const current = unwrapCallee(node);
  if (current.type === "Identifier") {
    return current.name;
  }
  if (current.type === "MemberExpression") {
    return propertyName(current);
  }
  return null;
}

function mentionsTauri(node) {
  const current = unwrapCallee(node);
  if (current.type === "Identifier") {
    return TAURI_GLOBALS.has(current.name);
  }
  if (current.type !== "MemberExpression") {
    return false;
  }
  const name = propertyName(current);
  if (name !== null && TAURI_GLOBALS.has(name)) {
    return true;
  }
  return mentionsTauri(current.object);
}

function isTauriSource(source) {
  if (source === "tauri") {
    return true;
  }
  if (source.startsWith("@tauri-apps/")) {
    return true;
  }
  return source.startsWith("tauri/");
}

function reportNetwork(context, node, name) {
  context.report({
    node,
    messageId: "network",
    data: { name },
  });
}

function checkInvocation(context, node) {
  if (mentionsTauri(node.callee)) {
    reportNetwork(context, node, "Tauri");
    return;
  }
  const name = namedCallee(node.callee);
  if (name !== null && NETWORK_CALLS.has(name)) {
    reportNetwork(context, node, name);
  }
}

function colourOf(value) {
  const text = value.trim();
  if (HEX_COLOUR.test(text)) {
    return text;
  }
  if (COLOUR_FUNCTION_TEXT.test(text)) {
    return text;
  }
  if (NAMED_COLOURS.has(text.toLowerCase())) {
    return text;
  }
  return null;
}

function reportColour(context, node, value) {
  if (typeof value !== "string") {
    return;
  }
  const found = colourOf(value);
  if (found === null) {
    return;
  }
  context.report({
    node,
    messageId: "colour",
    data: { value: found },
  });
}

function isColourFunction(name) {
  return COLOUR_FUNCTIONS.has(name.toLowerCase());
}

function maskComments(text) {
  return text.replace(/\/\*[\s\S]*?\*\//g, (comment) =>
    comment.replace(/[^\n]/g, " "),
  );
}

function locationAt(text, index, length) {
  let line = 1;
  let column = 0;
  for (let cursor = 0; cursor < index; cursor += 1) {
    if (text[cursor] === "\n") {
      line += 1;
      column = 0;
      continue;
    }
    column += 1;
  }
  return {
    start: { line, column },
    end: { line, column: column + length },
  };
}

function reportPattern(context, text, pattern) {
  const matcher = new RegExp(pattern.source, pattern.flags);
  for (const match of text.matchAll(matcher)) {
    context.report({
      loc: locationAt(text, match.index, match[0].length),
      messageId: "colour",
      data: { value: match[0] },
    });
  }
}

function reportCss(context) {
  const visible = maskComments(context.sourceCode.getText());
  reportPattern(context, visible, HEX_IN_TEXT);
  reportPattern(context, visible, FUNCTION_IN_TEXT);
  reportPattern(context, visible, NAMED_IN_TEXT);
}

function createImport(context) {
  return {
    ImportDeclaration(node) {
      checkImport(context, node, node.source.value);
    },
    ExportAllDeclaration(node) {
      checkImport(context, node, node.source.value);
    },
    ExportNamedDeclaration(node) {
      if (!node.source) {
        return;
      }
      checkImport(context, node, node.source.value);
    },
    ImportExpression(node) {
      if (node.source.type !== "Literal" || typeof node.source.value !== "string") {
        return;
      }
      checkImport(context, node, node.source.value);
    },
  };
}

function createNoNetwork(context) {
  if (allowsNetwork(context.filename)) {
    return {};
  }
  return {
    ImportDeclaration(node) {
      if (isTauriSource(node.source.value)) {
        reportNetwork(context, node, node.source.value);
      }
    },
    CallExpression(node) {
      checkInvocation(context, node);
    },
    NewExpression(node) {
      checkInvocation(context, node);
    },
  };
}

function createNoColour(context) {
  if (isTokensFile(context.filename)) {
    return {};
  }
  if (isCss(context.filename)) {
    return {
      Program() {
        reportCss(context);
      },
    };
  }
  return {
    Literal(node) {
      reportColour(context, node, node.value);
    },
    TemplateLiteral(node) {
      if (node.expressions.length > 0) {
        return;
      }
      reportColour(context, node, node.quasis[0].value.cooked);
    },
    CallExpression(node) {
      const name = namedCallee(node.callee);
      if (name !== null && isColourFunction(name)) {
        context.report({
          node,
          messageId: "colour",
          data: { value: name },
        });
      }
    },
  };
}

function rule(description, messages, create) {
  return {
    meta: {
      type: "problem",
      docs: { description },
      schema: [],
      messages,
    },
    create,
  };
}

function parseCss(code) {
  const lines = code.split("\n");
  const last = lines[lines.length - 1];
  return {
    type: "Program",
    body: [],
    sourceType: "script",
    loc: {
      start: { line: 1, column: 0 },
      end: { line: lines.length, column: last.length },
    },
    range: [0, code.length],
    tokens: [],
    comments: [],
  };
}

function cssScope(program) {
  const variables = new Map();
  const scope = {
    set: variables,
    variables: [],
    through: [],
    childScopes: [],
    block: program,
  };
  return {
    scopes: [scope],
    addGlobals(names) {
      for (const name of names) {
        const variable = { name, identifiers: [], defs: [] };
        variables.set(name, variable);
        scope.variables.push(variable);
      }
    },
  };
}

const cssParser = {
  parseForESLint(code) {
    const ast = parseCss(code);
    return {
      ast,
      visitorKeys: { Program: [] },
      scopeManager: cssScope(ast),
    };
  },
};

module.exports = {
  meta: {
    name: "layers",
    version: "0.1.0",
  },
  rules: {
    import: rule(
      "A file imports only from its own layer or a lower layer.",
      {
        import:
          "Layer '{{source}}' cannot import layer '{{target}}'.",
      },
      createImport,
    ),
    "no-network": rule(
      "fetch, EventSource, XMLHttpRequest, WebSocket and Tauri only in web/api-client and web/data.",
      {
        network:
          "Network access '{{name}}' is only allowed in web/api-client and web/data.",
      },
      createNoNetwork,
    ),
    "no-colour": rule(
      "#abc, rgb(), hsl(), oklch() and colour names only in web/design/tokens.css.",
      {
        colour: "Colour '{{value}}' is only allowed in web/design/tokens.css.",
      },
      createNoColour,
    ),
  },
  cssParser,
};
