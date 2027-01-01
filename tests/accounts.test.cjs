const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const context = {};
vm.runInNewContext(fs.readFileSync(require.resolve('../src/accounts.js'),'utf8'),context);
const rows = [
  ['a','x',20,100],['b','y',80,100],['a','x',23,101],['a','y',25,100],
  ['a','y',27,200],['a','y',27,200],[null,'x',50,100]
].map(([account,model,used,reset],i)=>({account,model,five:{used,reset},timestamp:new Date(1000*i).toISOString(),input:10,output:1}));
context.indexQuota(rows);
const {accounts,unknown} = context.summarizeQuota(rows,0);
assert.equal(unknown,1);
assert.equal(accounts.get('b').total.five,undefined);
const a = accounts.get('a');
assert.equal(a.total.calls,5);
assert.equal(a.total.input,50);
assert.equal(a.models.get('x').five,3);
assert.equal(a.models.get('y').five,0);
assert.equal(a.mixed.five,2);
assert.equal(a.total.five,5);
assert.equal(context.summarizeQuota(rows,2000).accounts.get('a').total.five,2);
