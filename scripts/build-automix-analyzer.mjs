import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const rootDir = path.resolve(__dirname, '..');

const isRelease = process.argv.includes('--release');
const args = ['build', '--manifest-path', 'backend/Cargo.toml', '-p', 'automix-analyzer'];
if (isRelease) {
    args.push('--release');
}

const result = spawnSync('cargo', args, {
    cwd: rootDir,
    stdio: 'inherit',
});

if (result.error) {
    console.error('Failed to run cargo:', result.error);
    process.exit(1);
}
if (result.status !== 0) {
    process.exit(result.status ?? 1);
}

if (isRelease) {
    const binName = process.platform === 'win32' ? 'automix-analyzer.exe' : 'automix-analyzer';
    const src = path.join(rootDir, 'backend', 'target', 'release', binName);
    const destDir = path.join(rootDir, 'backend', 'tauri', 'resources', 'automix');
    const dest = path.join(destDir, binName);
    fs.mkdirSync(destDir, { recursive: true });
    fs.copyFileSync(src, dest);
}
