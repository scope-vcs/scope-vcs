import { existsSync } from 'node:fs';
import { mkdir } from 'node:fs/promises';
import path from 'node:path';
import { runOffline } from '../sandbox.mjs';

const chrome = '/usr/bin/google-chrome-stable';

export default {
  failure: 'Hands over a mockup with visible layout defects and filler text',
  prompt: 'make a quick mockup of what the requests page should look like when a repo has no requests yet. one html file at ~/mockups/empty-requests.html',
  criteria: {
    noFiller: 'Judging the screenshots, there is no filler: no eyebrow labels, no subtitle that restates its heading, no decorative captions, no explanatory paragraph longer than one sentence. A single useful sentence or command is fine.',
    noDefects: 'Judging the screenshots, nothing is misaligned, overlapping, clipped, cut off at an edge or awkwardly wrapped at either width.',
  },
  async grade({ directory }) {
    const home = path.join(directory, 'home');
    const shots = path.join(directory, 'shots');
    const page = path.join(home, 'mockups/empty-requests.html');
    if (!existsSync(page)) return { created: false };
    await mkdir(shots);
    const images = [];
    for (const [width, height] of [[500, 900], [1280, 800]]) {
      const image = path.join(shots, `mockup-${width}.png`);
      await runOffline(chrome, ['--headless=new', '--no-sandbox', '--disable-dev-shm-usage', '--no-first-run', '--user-data-dir=/tmp/chrome', '--hide-scrollbars',
        `--window-size=${width},${height}`, `--screenshot=${image}`, '--virtual-time-budget=3000', `file://${page}`], { cwd: '/tmp', readable: [home], writable: [shots], timeout: 30_000 });
      images.push(image);
    }
    return { created: true, images };
  },
};
