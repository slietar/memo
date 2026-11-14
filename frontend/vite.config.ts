import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';
import { VitePWA } from 'vite-plugin-pwa';

export default defineConfig({
  plugins: [
    react(),
    VitePWA({
      // New versions wait until the user taps Reload (see src/update.ts).
      registerType: 'prompt',
      // `MEMO_DEV_SW=1 npm run dev` also registers the service worker in
      // development, to try notifications without a production build.
      devOptions: { enabled: process.env.MEMO_DEV_SW === '1' },
      includeAssets: ['favicon.svg', 'apple-touch-icon.png'],
      manifest: {
        name: 'Memo',
        short_name: 'Memo',
        description: 'Spaced repetition for your Markdown notes',
        theme_color: '#1f2933',
        background_color: '#f7f5f0',
        display: 'standalone',
        start_url: '/',
        icons: [
          { src: 'pwa-192.png', sizes: '192x192', type: 'image/png' },
          { src: 'pwa-512.png', sizes: '512x512', type: 'image/png' },
          { src: 'pwa-512.png', sizes: '512x512', type: 'image/png', purpose: 'maskable' },
        ],
      },
      workbox: {
        // The API is never cached by the service worker: review data lives
        // in IndexedDB (see src/db.ts) and is synced explicitly.
        navigateFallbackDenylist: [/^\/api\//],
        // Web Push: `push` and `notificationclick` handlers.
        importScripts: ['push-sw.js'],
        // Bundle Workbox into sw.js. Otherwise sw.js loads it as a separate
        // module and runs everything (importScripts included) in a promise
        // callback, after the worker's first evaluation, which browsers
        // reject: push-sw.js never loaded and pushes showed nothing.
        inlineWorkboxRuntime: true,
      },
    }),
  ],
  server: {
    proxy: { '/api': 'http://127.0.0.1:3000' },
  },
});
