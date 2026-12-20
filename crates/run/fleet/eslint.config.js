// Lints the fleet's own scripts. Each app lints itself with its own configuration
// (apps/<slug>/packages/frontend/eslint.config.js), through `npm run lint`.
import js from '@eslint/js';
import globals from 'globals';

export default [
  { ignores: ['apps/**', 'packages/**', 'node_modules/**'] },
  js.configs.recommended,
  {
    files: ['**/*.{js,mjs}'],
    languageOptions: { ecmaVersion: 2023, sourceType: 'module', globals: globals.node },
  },
];
