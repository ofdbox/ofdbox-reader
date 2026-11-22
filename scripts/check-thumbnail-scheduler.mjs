// Checks the thumbnail scheduler: newest-first order, cancellation, and supersede.
//
//   node scripts/check-thumbnail-scheduler.mjs

import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';

const uiRequire = createRequire(new URL('../ui/package.json', import.meta.url));
const { build } = uiRequire('esbuild');
const entry = fileURLToPath(new URL('../ui/src/lib/thumbnail-scheduler.ts', import.meta.url));

const bundle = await build({
  entryPoints: [entry],
  bundle: true,
  format: 'esm',
  platform: 'node',
  write: false,
  logLevel: 'silent'
});
const mod = await import(
  `data:text/javascript;base64,${Buffer.from(bundle.outputFiles[0].text).toString('base64')}`
);
const { ThumbnailScheduler, ThumbnailCancelled } = mod;

const fake = () => ({ close() {} });
const assert = (condition, message) => {
  if (!condition) {
    console.error(`FAIL: ${message}`);
    process.exit(1);
  }
};

// 1) Newest-first: queue 1..5, only #5 should run first.
{
  const scheduler = new ThumbnailScheduler(16);
  const order = [];
  const promises = [1, 2, 3, 4, 5].map((page) =>
    scheduler.request(`p${page}`, async () => {
      order.push(page);
      return fake();
    })
  );
  await Promise.all(promises);
  assert(order.join(',') === '5,4,3,2,1', `newest-first order, got ${order.join(',')}`);
}

// 2) Cancelled requests never run.
{
  const scheduler = new ThumbnailScheduler(16);
  const order = [];
  const first = scheduler.request('a', async () => {
    order.push('a');
    return fake();
  });
  const second = scheduler.request('b', async () => {
    order.push('b');
    return fake();
  });
  scheduler.cancel('a');
  const results = await Promise.allSettled([first, second]);
  assert(results[0].status === 'rejected' && results[0].reason instanceof ThumbnailCancelled, 'cancelled request rejects');
  assert(results[1].status === 'fulfilled', 'later request still resolves');
  assert(order.join(',') === 'b', `only the live request ran, got ${order.join(',')}`);
}

// 3) Same key supersedes the queued request.
{
  const scheduler = new ThumbnailScheduler(16);
  const order = [];
  const a = scheduler.request('same', async () => {
    order.push('old');
    return fake();
  });
  const b = scheduler.request('same', async () => {
    order.push('new');
    return fake();
  });
  const results = await Promise.allSettled([a, b]);
  assert(results[0].status === 'rejected', 'superseded request rejects');
  assert(order.join(',') === 'new', `only the new request ran, got ${order.join(',')}`);
}

// 4) A burst larger than the limit keeps the queue bounded.
{
  const scheduler = new ThumbnailScheduler(4);
  const promises = [];
  for (let page = 0; page < 20; page += 1) {
    promises.push(scheduler.request(`q${page}`, async () => fake()).catch(() => fake()));
  }
  assert(scheduler.size <= 4, `queue bounded, size=${scheduler.size}`);
  await Promise.all(promises);
}

// 5) Priority wins over recency (the current page renders first).
{
  const scheduler = new ThumbnailScheduler(16);
  const order = [];
  const promises = [
    scheduler.request('low-1', async () => {
      order.push('low-1');
      return fake();
    }),
    scheduler.request(
      'current',
      async () => {
        order.push('current');
        return fake();
      },
      1
    ),
    scheduler.request('low-2', async () => {
      order.push('low-2');
      return fake();
    })
  ];
  await Promise.all(promises);
  assert(order[0] === 'current', `priority first, got ${order.join(',')}`);
  assert(order.join(',') === 'current,low-2,low-1', `then newest-first, got ${order.join(',')}`);
}

console.log('thumbnail scheduler: newest-first, priority, cancellation, supersede and bounded queue OK');
