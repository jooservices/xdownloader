const tseslint = require("typescript-eslint");

module.exports = tseslint.config(
  {
    ignores: ["**/node_modules/**", "**/dist/**"],
  },
  {
    files: ["**/*.ts"],
    languageOptions: {
      parser: tseslint.parser,
      sourceType: "module",
    },
    plugins: {
      "@typescript-eslint": tseslint.plugin,
    },
    rules: {
      complexity: ["error", 10],
      "@typescript-eslint/no-explicit-any": "error",
    },
  },
);
