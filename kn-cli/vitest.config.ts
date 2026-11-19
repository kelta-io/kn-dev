import { defineConfig } from 'vitest/config';

export default defineConfig({
  // Bun compiles `import … with { type: 'text' }` (docs/*.md, kn-dev spec p5/22 C4); Vite needs this.
  plugins: [
    {
      name: 'markdown-as-text',
      transform(code, id) {
        return id.endsWith('.md') ? { code: `export default ${JSON.stringify(code)};`, map: null } : null;
      },
    },
  ],
  test: {
    environment: 'node',
    include: ['src/**/*.test.ts'],
    restoreMocks: true,
    coverage: {
      provider: 'v8',
      include: ['src/**/*.ts'],
      exclude: ['**/*.test.ts', 'src/testing/**', 'src/main.ts', 'src/platform/bun.ts'],
      reporter: ['text-summary'],
    },
  },
});
