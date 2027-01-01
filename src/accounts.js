const quotaCalls = new Map();
let quotaCursor = 0, loadingQuota = false;
const quotaWindows = ['five', 'week'];

function quotaDelta(before, now) {
  // Reset timestamps can drift by a second. Never bridge resets or missing readings.
  if (!before?.reset || !now?.reset || Math.abs(now.reset - before.reset) > 2 || now.used < before.used) return null;
  return now.used - before.used;
}

function indexQuota(rows) {
  const last = new Map();
  for (const q of rows.sort((a,b) => a.timestamp.localeCompare(b.timestamp) || a.seq-b.seq)) {
    const prev = last.get(q.account);
    q.delta = {};
    q.previous = prev?.timestamp;
    q.sameModel = prev?.model === q.model;
    for (const k of quotaWindows) q.delta[k] = quotaDelta(prev?.[k],q[k]);
    if (q.account) last.set(q.account,q);
  }
}

function points(n) { return n == null ? '—' : '+' + Number(n.toFixed(2)) + ' pp'; }
function quotaLabel(q,k) {
  if (!q[k]) return '—';
  return q[k].used + '%' + (q.delta[k] == null ? '' : ' (' + points(q.delta[k]) + ')');
}
function fillQuota(tr) {
  const q = quotaCalls.get(tr.dataset.call);
  if (!q) return;
  const cell = tr.querySelector('.account');
  cell.textContent = q.account?.slice(0,8) || 'Unknown';
  cell.title = q.account || 'Account ID unavailable';
  tr.querySelector('.quota').textContent = quotaWindows.map(k=>quotaLabel(q,k)).join(' / ');
}

async function loadQuota() {
  if (loadingQuota) return;
  loadingQuota = true;
  try {
    const response = await fetch('/api/accounts?after=' + quotaCursor);
    if (!response.ok) throw Error(response.status);
    const rows = await response.json();
    if (rows.length) {
      for (const q of rows) quotaCalls.set(q.id,q);
      quotaCursor = rows[rows.length-1].seq;
      indexQuota(Array.from(quotaCalls.values()));
      document.querySelectorAll('#tbody tr[data-call]').forEach(fillQuota);
    }
    if (document.getElementById('tab-accounts').classList.contains('active')) renderAccounts();
  } catch(e) {
    document.getElementById('account-list').textContent = 'Could not load quota readings: ' + e.message;
  } finally { loadingQuota = false; }
}

function summarizeQuota(rows, since) {
  const accounts = new Map();
  let unknown = 0;
  for (const q of rows) {
    if (Date.parse(q.timestamp) < since) continue;
    if (!q.account) { unknown++; continue; }
    if (!accounts.has(q.account)) accounts.set(q.account,{models:new Map(),total:{},mixed:{},last:{}});
    const a = accounts.get(q.account);
    if (!a.models.has(q.model)) a.models.set(q.model,{});
    const model = a.models.get(q.model);
    for (const item of [a.total,model]) {
      item.calls = (item.calls || 0) + 1;
      for (const key of ['input','output','cached']) {
        if (q[key] != null) item[key] = (item[key] || 0) + q[key];
      }
    }
    for (const k of quotaWindows) {
      if (q[k] && (!a.last[k] || q.timestamp >= a.last[k].timestamp)) a.last[k] = q;
      if (q.delta[k] == null || Date.parse(q.previous) < since) continue;
      for (const item of [a.total, q.sameModel ? model : a.mixed]) item[k] = (item[k] || 0) + q.delta[k];
    }
  }
  return {accounts,unknown};
}

function renderAccounts() {
  const hours = Number(document.getElementById('quota-period').value);
  const {accounts,unknown} = summarizeQuota(quotaCalls.values(),hours ? Date.now()-hours*3600000 : 0);
  const list = document.getElementById('account-list');
  list.textContent = accounts.size + ' tracked accounts · ' + unknown + ' calls without account ID excluded';
  for (const [id,a] of accounts) {
    const card = document.createElement('section');
    card.className = 'quota-card';
    const title = document.createElement('strong');
    title.textContent = 'Account ' + id;
    card.append(title);
    for (const k of quotaWindows) {
      const q = a.last[k];
      const line = document.createElement('div');
      line.textContent = k==='five' ? '5 hours' : '7 days ';
      if (q) {
        const {used,reset} = q[k];
        const bar = document.createElement('progress');
        bar.max = 100; bar.value = used;
        line.append(bar, used + '% used · ' + Number((100-used).toFixed(2)) + '% remaining · observed ' + new Date(q.timestamp).toLocaleString());
        if (reset) line.append((reset*1000<Date.now()?' · window ended ':' · resets ') + new Date(reset*1000).toLocaleString());
      } else line.append(' · no reading');
      card.append(line);
    }
    const table = document.createElement('table');
    table.className = 'call-table';
    const head = table.createTHead().insertRow();
    for (const label of ['Model','Calls','Input','Cached input','Output','Total tokens','5h change','7d change']) {
      const th = document.createElement('th'); th.textContent = label; head.append(th);
    }
    const body = table.createTBody();
    function add(name,item) {
      const row = body.insertRow();
      const total = item.input == null || item.output == null ? null : item.input+item.output;
      for (const value of [name,item.calls,item.input,item.cached,item.output,total,points(item.five),points(item.week)]) {
        row.insertCell().textContent = value?.toLocaleString() ?? '—';
      }
    }
    for (const [model,m] of Array.from(a.models).sort((x,y)=>(y[1].five||0)-(x[1].five||0))) add(model,m);
    if (Object.keys(a.mixed).length) add('Model switches',a.mixed);
    add('Account total',a.total);
    card.append(table);
    list.append(card);
  }
}
