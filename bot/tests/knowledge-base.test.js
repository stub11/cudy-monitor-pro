'use strict';
/** The committed knowledge base must always match the public documentation. */
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const { build, serialize, OUTPUT } = require('../scripts/build-knowledge-base.js');

test('committed knowledge-base.json is in sync with the public docs', () => {
  const expected = serialize(build());
  const current = fs.readFileSync(OUTPUT, 'utf8');
  assert.equal(current, expected,
    'knowledge base is stale: run node bot/scripts/build-knowledge-base.js');
});

test('knowledge base generation is deterministic', () => {
  assert.equal(serialize(build()), serialize(build()));
});

test('every knowledge base topic points at an existing public section', () => {
  for (const topic of build().topics) {
    const [file, heading] = topic.source.split('#');
    assert.ok(fs.existsSync(require('node:path').join(__dirname, '..', '..', file)), file);
    const source = fs.readFileSync(require('node:path').join(__dirname, '..', '..', file), 'utf8');
    assert.ok(source.includes(heading), `${file}#${heading}`);
  }
});
