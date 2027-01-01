import { cp, mkdir, readFile, rename, rm, writeFile } from 'node:fs/promises';

const staging = new URL('../dist-staging/', import.meta.url);
const dist = new URL('../dist/', import.meta.url);
await mkdir(new URL('assets/', dist), { recursive: true });
// Keep prior hashed assets so clients with an earlier index can finish loading.
await cp(new URL('assets/', staging), new URL('assets/', dist), { recursive: true, force: true });
const html = await readFile(new URL('index.html', staging));
const temporary = new URL('index.html.next', dist);
await writeFile(temporary, html);
await rename(temporary, new URL('index.html', dist));
await rm(staging, { recursive: true });
