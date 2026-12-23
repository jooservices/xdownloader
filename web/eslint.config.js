const tseslint = require("typescript-eslint");
const layers = require("./eslint-layers");

module.exports = tseslint.config(
  {
    ignores: ["**/node_modules/**", "**/dist/**", "api-client/schema.ts"],
  },
  {
    files: ["**/*.{ts,tsx}"],
    languageOptions: {
      parser: tseslint.parser,
      sourceType: "module",
      parserOptions: {
        ecmaFeatures: { jsx: true },
      },
    },
    plugins: {
      "@typescript-eslint": tseslint.plugin,
      layers,
    },
    rules: {
      complexity: ["error", 10],
      "@typescript-eslint/no-explicit-any": "error",
      "layers/import": "error",
      "layers/no-network": "error",
      "layers/no-colour": "error",
    },
  },
  {
    files: ["**/*.css"],
    plugins: { layers },
    languageOptions: {
      parser: layers.cssParser,
    },
    rules: {
      "layers/no-colour": "error",
    },
  },
  {
    files: ["eslint-layers/**/*.js"],
    languageOptions: {
      sourceType: "commonjs",
      ecmaVersion: 2024,
    },
    rules: {
      complexity: ["error", 10],
    },
  },
);
