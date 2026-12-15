// SPDX-License-Identifier: AGPL-3.0-only
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const dir = fileURLToPath(new URL('.', import.meta.url));
const temp = mkdtempSync(join(tmpdir(), 'ordo-openpencil-'));
const run = (...args) => execFileSync('openpencil', args, { cwd: dir, stdio: 'inherit' });
const fig = 'ordo-redesign.fig';
try {
  const seed = join(temp, 'seed.html');
  const input = join(temp, 'seed.fig');
  writeFileSync(seed, '<!doctype html><html lang="en"><meta charset="utf-8"><title>Ordo</title><body><p>Ordo</p></body></html>');
  run('import', seed, '--no-icon-names', '-o', input);
  const result = spawnSync('openpencil', ['eval', input, '--stdin', '-o', fig], {
    cwd: dir, input: readFileSync(join(dir, 'ordo.design.js')), stdio: ['pipe', 'inherit', 'inherit'],
  });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error('Native design generation failed');
  mkdirSync(join(dir, 'previews'), { recursive: true });
  const list = (...args) => JSON.parse(execFileSync('openpencil', [...args, '--json'], { cwd: dir, encoding: 'utf8' }));
  for (const page of list('pages', fig).pages) {
    const frames = list('find', fig, '--page-id', page.id, '--type', 'FRAME', '--limit', '2000').nodes;
    for (const { id, name } of frames.filter(({name}) => /^\d\d[a-z]?-[a-z-]+(?:7day)?$/.test(name))) {
      run('export', fig, '--node', id, '--font-policy', 'strict', '-s', '2', '-o', join('previews', name + '.png'));
    }
  }
} finally {
  rmSync(temp, { recursive: true, force: true });
}
