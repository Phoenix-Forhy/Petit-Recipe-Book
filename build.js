/* 由 data/recipes.json 生成 data/data.js（页面直接读取，无需服务器）
   用法： node build.js
*/
const fs = require('fs');
const path = require('path');

const src = path.join(__dirname, 'data', 'recipes.json');
const out = path.join(__dirname, 'data', 'data.js');

const db = JSON.parse(fs.readFileSync(src, 'utf8'));

// 基本校验
const ids = db.recipes.map(r => r.id);
const dup = ids.filter((v, i) => ids.indexOf(v) !== i);
if (dup.length) {
  console.error('✗ 菜谱编号重复：', dup);
  process.exit(1);
}
const matIds = new Set(db.materials.map(m => m.id));
const bad = [];
db.recipes.forEach(r => (r.slots || []).forEach(s => {
  if (s.req.type === 'item' && !matIds.has(s.req.id)) bad.push(r.name + ' → ' + s.req.id);
  if (s.req.type === 'anyof' && !Array.isArray(s.req.ids)) bad.push(r.name + ' → anyof 结构错误');
}));
if (bad.length) {
  console.error('✗ 引用了不存在的食材：', bad);
  process.exit(1);
}

fs.writeFileSync(out, 'window.SBG_DATA=' + JSON.stringify(db) + ';');

const byCat = {};
db.recipes.forEach(r => byCat[r.cat] = (byCat[r.cat] || 0) + 1);
console.log('✓ 已生成 data/data.js');
console.log('  菜谱 ' + db.recipes.length + ' 道：' + Object.entries(byCat).map(([k, v]) => k + ' ' + v).join(' / '));
console.log('  食材 ' + db.materials.length + ' 种');
