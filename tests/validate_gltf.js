// Validate glTF/GLB files with the Khronos glTF-Validator (npm gltf-validator).
const v = require(process.env.GLTF_VALIDATOR || '/workspace/tools/gltfval/node_modules/gltf-validator');
const fs = require('fs');
const path = require('path');
(async () => {
  let bad = 0;
  for (const f of process.argv.slice(2)) {
    const r = await v.validateBytes(new Uint8Array(fs.readFileSync(f)), { uri: path.basename(f), maxIssues: 50 });
    const i = r.issues;
    console.log(`${path.basename(f)}: errors=${i.numErrors} warnings=${i.numWarnings} infos=${i.numInfos}`);
    for (const m of i.messages.filter(m => m.severity <= 1).slice(0, 15)) console.log(`   [${m.severity === 0 ? 'E' : 'W'}] ${m.code} ${m.pointer || ''} ${m.message}`);
    if (i.numErrors) bad++;
  }
  process.exit(bad ? 1 : 0);
})();
