import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { join, resolve } from 'node:path';

const root = resolve(import.meta.dirname, '..');
const targetDir = join(root, 'backend/tauri/resources/automix');
const stagingDir = join(root, 'temp/automix-deps');

const EXPECTED_MODELS = {
  'beat_this.onnx': 'bf9885805ce12990bdbf85ebf334eda13ee6323d19b38ea7625897c6611a03bf',
  'mel-filterbank.bin': '1ee975d96f44ccf2c3bfe37825c1c1f0b089f5703c7a12a84b1f0a3bce004533',
  'UVR-MDX-NET-Voc_FT.onnx': '1f902f374ddd851582ff116487dfc3dc7187f0e919aa71bdc8071e9daac7ec53',
};

const SOURCE_FILES = [
  {
    url: 'https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime.directml/1.24.1/microsoft.ml.onnxruntime.directml.1.24.1.nupkg',
    name: 'onnxruntime-directml.nupkg',
    hash: 'd5521507b32c638f1f29de42cb18f21182d40a7541398786d44e38f4a1d869f1',
  },
  {
    url: 'https://api.nuget.org/v3-flatcontainer/microsoft.ai.directml/1.15.4/microsoft.ai.directml.1.15.4.nupkg',
    name: 'directml.nupkg',
    hash: '4e7cb7ddce8cf837a7a75dc029209b520ca0101470fcdf275c1f49736a3615b9',
  },
  {
    url: 'https://huggingface.co/musetric/beat-this-onnx/resolve/25308706dda545c0d5950065bb0604ad71bcf1f5/beat_this.onnx',
    name: 'automix-sources/beat_this.onnx',
    hash: '1337dc6c21257ed6b803418efc320df42b5d8eb296ef16648ef60457cd4b9e55',
  },
  {
    url: 'https://huggingface.co/musetric/beat-this-onnx/resolve/25308706dda545c0d5950065bb0604ad71bcf1f5/mel-filterbank.bin',
    name: 'automix-models/mel-filterbank.bin',
    hash: '1ee975d96f44ccf2c3bfe37825c1c1f0b089f5703c7a12a84b1f0a3bce004533',
  },
  {
    url: 'https://huggingface.co/Blane187/all_public_uvr_models/resolve/fddec39677560e41e3194f24a9e4c4cd32ef0e83/UVR-MDX-NET-Voc_FT.onnx',
    name: 'automix-sources/UVR-MDX-NET-Voc_FT.onnx',
    hash: '534b2070fcc7df514b13ef660dc8cbb328679c2374d04354a5c42bb14ecce111',
  },
];

const RUNTIME_DLLS = [
  ['onnxruntime-directml-1.24.1/runtimes/win-x64/native/onnxruntime.dll', 'onnxruntime.dll'],
  [
    'onnxruntime-directml-1.24.1/runtimes/win-x64/native/onnxruntime_providers_shared.dll',
    'onnxruntime_providers_shared.dll',
  ],
  ['directml-1.15.4/bin/x64-win/DirectML.dll', 'DirectML.dll'],
];

function sha256(file) {
  return createHash('sha256').update(readFileSync(file)).digest('hex');
}

function verifyTargets(throwOnError = false) {
  for (const [name, expected] of Object.entries(EXPECTED_MODELS)) {
    const file = join(targetDir, name);
    if (!existsSync(file)) {
      if (throwOnError) throw new Error(`Missing AutoMix model: ${file}`);
      return false;
    }
    if (sha256(file) !== expected) {
      if (throwOnError) throw new Error(`AutoMix model hash mismatch: ${file}`);
      return false;
    }
  }
  for (const [, fileName] of RUNTIME_DLLS) {
    const file = join(targetDir, fileName);
    if (!existsSync(file) || statSync(file).size === 0) {
      if (throwOnError) throw new Error(`Missing AutoMix runtime library: ${file}`);
      return false;
    }
  }
  return true;
}

function parseFromArg() {
  const index = process.argv.indexOf('--from');
  if (index !== -1 && process.argv[index + 1]) {
    return resolve(process.argv[index + 1]);
  }
  if (process.env.AUTOMIX_DEPS_SOURCE) {
    return resolve(process.env.AUTOMIX_DEPS_SOURCE);
  }
  return null;
}

function copyVerifiedModelsFrom(sourceRoot) {
  const modelsDir = existsSync(join(sourceRoot, 'automix-models'))
    ? join(sourceRoot, 'automix-models')
    : sourceRoot;

  for (const [name, expected] of Object.entries(EXPECTED_MODELS)) {
    const src = join(modelsDir, name);
    const dst = join(targetDir, name);
    if (existsSync(dst) && sha256(dst) === expected) continue;
    if (!existsSync(src)) return false;
    if (sha256(src) !== expected) {
      throw new Error(`Model hash mismatch in ${src}`);
    }
    copyFileSync(src, dst);
  }

  for (const [rel, fileName] of RUNTIME_DLLS) {
    const dst = join(targetDir, fileName);
    if (existsSync(dst)) continue;
    const nested = join(sourceRoot, rel);
    const flat = join(sourceRoot, fileName);
    const src = existsSync(nested) ? nested : existsSync(flat) ? flat : null;
    if (!src) return false;
    copyFileSync(src, dst);
  }
  return true;
}

async function downloadAndProvision() {
  mkdirSync(stagingDir, { recursive: true });
  for (const { url, name, hash } of SOURCE_FILES) {
    const destination = join(stagingDir, name);
    mkdirSync(resolve(destination, '..'), { recursive: true });
    if (existsSync(destination) && sha256(destination) === hash) continue;
    console.log(`Downloading ${name}...`);
    const response = await fetch(url);
    if (!response.ok) throw new Error(`Download failed (${response.status}): ${url}`);
    const bytes = Buffer.from(await response.arrayBuffer());
    if (createHash('sha256').update(bytes).digest('hex') !== hash) {
      throw new Error(`Dependency hash mismatch: ${name}`);
    }
    writeFileSync(destination, bytes);
  }

  for (const [archive, directory, marker] of [
    [
      'onnxruntime-directml.nupkg',
      'onnxruntime-directml-1.24.1',
      'runtimes/win-x64/native/onnxruntime.dll',
    ],
    ['directml.nupkg', 'directml-1.15.4', 'bin/x64-win/DirectML.dll'],
  ]) {
    if (existsSync(join(stagingDir, directory, marker))) continue;
    mkdirSync(join(stagingDir, directory), { recursive: true });
    execFileSync('tar', ['-xf', join(stagingDir, archive), '-C', join(stagingDir, directory)]);
  }

  copyFileSync(
    join(stagingDir, 'automix-models/mel-filterbank.bin'),
    join(targetDir, 'mel-filterbank.bin'),
  );

  for (const [name, expected] of [
    ['beat_this.onnx', EXPECTED_MODELS['beat_this.onnx']],
    ['UVR-MDX-NET-Voc_FT.onnx', EXPECTED_MODELS['UVR-MDX-NET-Voc_FT.onnx']],
  ]) {
    const destination = join(targetDir, name);
    if (existsSync(destination) && sha256(destination) === expected) continue;
    execFileSync(
      'uv',
      [
        'run',
        '--no-project',
        '--python=3.12',
        '--with=onnx==1.17.0',
        '--with=onnxconverter-common==1.14.0',
        '--with=numpy==1.26.4',
        'python',
        '-I',
        join(root, 'scripts/automix-fp16.py'),
        join(stagingDir, 'automix-sources', name),
        destination,
      ],
      { windowsHide: true, stdio: 'inherit' },
    );
    if (sha256(destination) !== expected) {
      throw new Error(`Converted model hash mismatch: ${name}`);
    }
  }

  for (const [rel, fileName] of RUNTIME_DLLS) {
    copyFileSync(join(stagingDir, rel), join(targetDir, fileName));
  }

  rmSync(stagingDir, { recursive: true, force: true });
}

mkdirSync(targetDir, { recursive: true });
const checkOnly = process.argv.includes('--check');
if (checkOnly) {
  verifyTargets(true);
  console.log('AutoMix models and DirectML runtime verified.');
  process.exit(0);
}

const fromSource = parseFromArg();
if (verifyTargets(false)) {
  console.log('AutoMix models and DirectML runtime already present & verified.');
} else if (fromSource && copyVerifiedModelsFrom(fromSource)) {
  console.log(`AutoMix models and DirectML runtime copied & verified from ${fromSource}`);
} else if (process.platform !== 'win32') {
  console.error('AutoMix dependency provisioning is currently supported on Windows x64 only.');
  process.exit(1);
} else {
  await downloadAndProvision();
  verifyTargets(true);
  console.log('AutoMix models and DirectML runtime downloaded & verified.');
}
