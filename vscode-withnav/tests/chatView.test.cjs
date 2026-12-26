const { test } = require("node:test");
const assert = require("node:assert/strict");
const Module = require("node:module");
const originalLoad = Module._load;
const noopDisposable = () => ({ dispose() {} });
let provider;
let deleteCommand;
const commandsById = new Map();
const vscode = {
  commands: { registerCommand(id, handler) { commandsById.set(id, handler); if (id === "withnav.deleteConversation") deleteCommand = handler; return noopDisposable(); } },
  Disposable: { from(...items) { return { dispose() { items.forEach(item => item.dispose()); } }; } },
  ViewColumn: { Active: 1 },
  window: {
    showErrorMessage() {},
    visibleTextEditors: [],
    registerWebviewViewProvider(_id, value) { provider = value; return noopDisposable(); },
    onDidChangeActiveTextEditor: noopDisposable,
    onDidChangeTextEditorSelection: noopDisposable,
    onDidChangeVisibleTextEditors: noopDisposable,
    tabGroups: { onDidChangeTabs: noopDisposable, all: [] },
  },
  workspace: { workspaceFolders: [] },
  Uri: { joinPath(_uri, ...parts) { return parts.join("/"); } },
};
Module._load = function (id, ...args) {
  if (id === "vscode") return vscode;
  return originalLoad.call(this, id, ...args);
};
/** A stand-in for `ExtensionContext.globalState`. */
function memento(initial = {}) {
  const values = new Map(Object.entries(initial));
  return { get: (key, fallback) => (values.has(key) ? values.get(key) : fallback), update: async (key, value) => { values.set(key, value); }, keys: () => [...values.keys()] };
}
const { registerChatView } = require("../out/tests/chatView.js");
const { CognitionBackend } = require("../out/tests/cognition.js");
Module._load = originalLoad;

test('the session list context menu deletes the right-clicked session after confirmation', async () => {
  const deleted = [];
  const backend = { listConversations: async () => [{ id: 'P', title: 'Work', updatedAt: '' }], deleteConversation: async id => deleted.push(id) };
  registerChatView({ extensionUri: 'extension', globalState: memento() }, backend);
  const menuDelete = commandsById.get('withnav.deleteSession');
  vscode.window.showWarningMessage = async () => undefined;
  await menuDelete({ sessionId: 'P' });
  assert.deepEqual(deleted, [], 'declining the confirmation keeps the session');
  vscode.window.showWarningMessage = async (_text, options) => { assert.equal(options.modal, true); return 'Delete'; };
  await menuDelete({});
  await menuDelete(undefined);
  assert.deepEqual(deleted, [], 'a menu call without a session id does nothing');
  await menuDelete({ sessionId: 'P' });
  assert.deepEqual(deleted, ['P']);
  const manifest = require('../package.json');
  assert.ok(manifest.contributes.menus['webview/context'].some(item => item.command === 'withnav.deleteSession' && /webviewSection == 'session'/.test(item.when)));
});

test('delete palette selects a workspace root and confirms its subagent count; cancellation is safe', async () => {
  const deleted = [];
  const backend = { listConversations: async () => [{ id: 'P', title: 'Work', updatedAt: '', subagentCount: 3 }], deleteConversation: async id => deleted.push(id) };
  registerChatView({ extensionUri: 'extension', globalState: memento() }, backend);
  vscode.window.showQuickPick = async items => { assert.equal(items[0].label, 'Work'); return items[0]; };
  vscode.window.showWarningMessage = async (text, options) => {
    assert.equal(text, 'Delete this conversation and its 3 subagent sessions? This cannot be undone.');
    assert.equal(options.modal, true); return 'Delete';
  };
  await deleteCommand();
  assert.deepEqual(deleted, ['P']);
  vscode.window.showWarningMessage = async () => undefined;
  await deleteCommand();
  vscode.window.showQuickPick = async () => undefined;
  await deleteCommand();
  assert.deepEqual(deleted, ['P']);
});

test('S1 real watchdog doubt continues with null; S3 confirmation revision rejects changed child; S4 late acceptance retains done', async t => {
  const {b,event,dom,tick}=fullChat(t);b.state.session='P';b.scheduleChildRead=()=>{};
  event('subagent.spawned',{parent_session_id:'P',child_session_id:'C',agent:'plan',goal:'work'});
  event('subagent.watchdog',{parent_session_id:'P',child_session_id:'C',verdict:'doubt'});
  let confirm;vscode.window.showWarningMessage=()=>new Promise(r=>confirm=r);
  let finish;const calls=[];t.mock.method(globalThis,'fetch',(url,init)=>{calls.push({url,...init});return new Promise(r=>finish=r);});
  const continueButton=()=>[...menuButtons(dom)].find(x=>x.textContent==='Continue');
  continueButton().click();event('subagent.done',{parent_session_id:'P',child_session_id:'C',outcome:'done'});confirm('Confirm');await tick();assert.equal(calls.length,0);
  b.state.children.get('C').state='watchdog';b.publishSubagents();
  vscode.window.showWarningMessage=async()=> 'Confirm';continueButton().click();await tick();
  assert.deepEqual(JSON.parse(calls[0].body),{pause_token:null});
  event('subagent.done',{parent_session_id:'P',child_session_id:'C',outcome:'done'});finish(new Response(JSON.stringify({accepted:true})));await tick();
  assert.equal(b.state.children.get('C').state,'done');assert.equal(continueButton(),undefined);
});
test('S2 panel inspection preserves pending parent send, skill refusal and model result; S9 parent snapshot stays', async t => {
  const {b,event,dom,tick,send,panels,prompt}=fullChat(t);b.state.session='P';b.scheduleChildRead=()=>{};
  event('subagent.spawned',{parent_session_id:'P',child_session_id:'C',agent:'plan',goal:'work'});
  const generation=b.currentGeneration();let finish;
  t.mock.method(globalThis,'fetch',(url)=>url.endsWith('/messages')?new Promise(r=>finish=r):Promise.resolve(new Response(JSON.stringify({parent_session_id:'P',promptable:false,child_status:'done',agent:'plan'}))));
  send('hello');dom.window.document.querySelector('.chip-sub').click();await tick();await tick();
  assert.equal(panels.length,1);assert.equal(b.currentGeneration(),generation);assert.equal(b.currentConversationId(),'P');
  finish(new Response(JSON.stringify({accepted:true})));await tick();assert.equal(prompt.value,'');
  assert.equal(panels[0].page.window.document.querySelector('.composer').hidden,true);
  const snapshot={incarnation:'I',revision:1,estimate_total:42,window:1000,breakdown:{system:1,rules:1,skills:1,tools:1,messages:38}};b.state.context=snapshot;b.emit({type:'usage',snapshot});
  const label=dom.window.document.querySelector('.ring-label').textContent;
  panels[0].send({type:'send',text:'forged',generation});await tick();assert.equal(prompt.value,'');
  assert.equal(dom.window.document.querySelector('.ring-label').textContent,label);
  send('/skill review check');await tick();finish(new Response(JSON.stringify({error:'Skill refused'}),{status:400}));await tick();assert.match(dom.window.document.querySelector('.command-error').textContent,/Skill refused/);
  b.state.commands.set('M',{draft:'/model next',name:'model',arguments:'next'});event('command.result',{operation_id:'M',name:'model',ok:false,error:'Model refused'});
  assert.match(dom.window.document.querySelector('.command-error').textContent,/Model refused/);
  panels[0].panel.dispose();
});
test('S5 panel replay cannot regress seq100 budget row; S6 terminal metadata seeds done; S8 panel disposal cancels stream', async t=>{
  const {b,event,dom,tick,panels}=fullChat(t);b.state.session='P';b.scheduleChildRead=()=>{};
  event('subagent.spawned',{parent_session_id:'P',child_session_id:'C',agent:'plan',goal:'work'});
  b.state.children.get('C').state='budget';b.state.childStateSeq.set('C',100);
  let controller;let signal;const encoder=new TextEncoder();
  t.mock.method(globalThis,'fetch',async(url,init)=>{
    if(url.endsWith('/events')){signal=init.signal;return new Response(new ReadableStream({start(c){controller=c;signal.addEventListener('abort',()=>c.close());}}));}
    return new Response(JSON.stringify({parent_session_id:'P',promptable:false,agent:'plan',child_status:'out_of_steps'}));
  });
  dom.window.document.querySelector('.chip-sub').click();await tick();await tick();
  controller.enqueue(encoder.encode('id: 10\ndata: '+JSON.stringify({seq:10,kind:'turn.start',payload:{turn_id:'T'}})+'\n\n'));await tick();
  assert.equal(b.state.children.get('C').state,'budget');
  panels[0].panel.dispose();assert.equal(signal.aborted,true);
  t.mock.method(globalThis,'fetch',async()=>new Response(JSON.stringify({sessions:[{id:'C',parent_session_id:'P',promptable:false,child_status:'done'}]})));
  delete b.listConversations;await b.listConversations();assert.equal(b.state.children.get('C').state,'done');
});
test('S7 two child reader EOFs both retry and resync clears cursor; S8 chat disposal cancels readers', async t=>{
  const {b,event,tick}=fullChat(t);b.state.session='P';
  const counts={};const encoder=new TextEncoder();
  t.mock.method(globalThis,'fetch',async(url,init)=>{
    const id=url.includes('/C/')?'C':'D';counts[id]=(counts[id]??0)+1;
    if(counts[id]===1)return new Response('event: resync\ndata: {}\n\n');
    return new Response(new ReadableStream({start(c){init.signal.addEventListener('abort',()=>{try{c.close();}catch{}});}}));
  });
  for(const id of ['C','D']){event('subagent.spawned',{parent_session_id:'P',child_session_id:id,agent:'plan',goal:'work'});b.state.childStateCursors.set(id,'100');}
  await new Promise(r=>setTimeout(r,900));await tick();
  assert(counts.C>=2&&counts.D>=2);assert.equal(b.state.childStateCursors.has('C'),false);assert.equal(b.state.childStateCursors.has('D'),false);
  const signals=[...b.state.childReads.values()];b.cancelPermissionReads();assert(signals.every(x=>x.signal.aborted));assert.equal(b.state.childRetryTimers.size,0);
});
test('S3 panel disposal cancels confirmation; S8 terminal panel replay EOF never reconnects', async t=>{
  const {b,event,dom,tick,panels}=fullChat(t);b.state.session='P';b.scheduleChildRead=()=>{};
  event('subagent.spawned',{parent_session_id:'P',child_session_id:'C',agent:'plan',goal:'work'});
  let streams=0;let posts=0;
  t.mock.method(globalThis,'fetch',async(url,init)=>{
    if(init.method==='POST'){posts++;return new Response(JSON.stringify({accepted:true}));}
    if(url.endsWith('/events')){streams++;return new Response('');}
    return new Response(JSON.stringify({parent_session_id:'P',promptable:false,agent:'plan',child_status:'done'}));
  });
  dom.window.document.querySelector('.chip-sub').click();await tick();await tick();
  await new Promise(r=>setTimeout(r,650));assert.equal(streams,1);
  b.state.children.get('C').state='budget';b.publishSubagents();
  let confirm;vscode.window.showWarningMessage=()=>new Promise(r=>confirm=r);
  panels[0].send({type:'controlChild',parentId:'P',childId:'C',action:'continue',generation:b.currentGeneration()});
  panels[0].panel.dispose();confirm('Confirm');await tick();assert.equal(posts,0);
});
test('S2.1 concurrent delayed opens reserve one panel then close and reopen', async t=>{
  const {b,event,dom,tick,panels}=fullChat(t);b.state.session='P';b.scheduleChildRead=()=>{};
  event('subagent.spawned',{parent_session_id:'P',child_session_id:'C',agent:'plan',goal:'work'});
  let finish;let count=0;
  t.mock.method(globalThis,'fetch',()=>{count++;return new Promise(r=>finish=r);});
  const open=()=>dom.window.document.querySelector('.chip-sub').click();open();open();assert.equal(count,1);
  finish(new Response(JSON.stringify({parent_session_id:'P',promptable:false,child_status:'done'})));await tick();await tick();assert.equal(panels.length,1);
  panels[0].panel.dispose();const before=count;open();assert.equal(count,before+1);
  finish(new Response(JSON.stringify({parent_session_id:'P',promptable:false,child_status:'done'})));await tick();await tick();assert.equal(panels.length,2);panels[1].panel.dispose();
});
test('S2.2 running metadata is real running but preserves newer budget and terminal projections', async t=>{
  const {b,event,dom,tick,panels}=fullChat(t);b.state.session='P';b.scheduleChildRead=()=>{};
  event('subagent.spawned',{parent_session_id:'P',child_session_id:'C',agent:'plan',goal:'work'});
  t.mock.method(globalThis,'fetch',async()=>new Response(JSON.stringify({parent_session_id:'P',promptable:false,child_status:'running'})));
  event('agent.yield',{child_session_id:'C',kind:'budget'});
  dom.window.document.querySelector('.chip-sub').click();await tick();await tick();assert.equal(b.state.children.get('C').state,'budget');
  event('subagent.done',{parent_session_id:'P',child_session_id:'C',outcome:'done'});
  b.seedChild(b.state,'C',{child_status:'active'});assert.equal(b.state.children.get('C').state,'done');
  assert.equal(b.childStatus('running'),'running');assert.equal(b.childStatus('active'),'running');panels[0].panel.dispose();
});
test('S2.3 terminal replay coalesces, ignores yields, retries delayed metadata and cancels hanging lookup', async t=>{
  const {b,event,tick}=fullChat(t);b.state.session='P';b.scheduleChildRead=()=>{};
  event('subagent.spawned',{parent_session_id:'P',child_session_id:'C',agent:'plan',goal:'work'});
  let count=0;let finish;let signal;
  t.mock.method(globalThis,'fetch',(_url,init)=>{count++;signal=init.signal;return new Promise(r=>finish=r);});
  for(let i=0;i<50;i++)event('turn.end',{child_session_id:'C',outcome:'yielded'});assert.equal(count,0);
  for(let i=0;i<50;i++)event('turn.end',{child_session_id:'C',outcome:'done'});assert.equal(count,1);
  finish(new Response(JSON.stringify({child_status:'running'})));await new Promise(r=>setTimeout(r,150));assert.equal(count,2);
  finish(new Response(JSON.stringify({child_status:'done'})));await tick();
  if(count===3){finish(new Response(JSON.stringify({child_status:'done'})));await tick();}
  assert.equal(b.state.children.get('C').state,'done');assert(count<=3);
  b.state.children.get('C').state='running';event('session.end',{child_session_id:'C'});assert.equal(signal.aborted,false);b.dispose();assert.equal(signal.aborted,true);
});
test('S2.4 two outstanding confirmed descriptors across accepted completion send one POST', async t=>{
  const {b,event,dom,tick}=fullChat(t);b.state.session='P';b.scheduleChildRead=()=>{};
  event('subagent.spawned',{parent_session_id:'P',child_session_id:'C',agent:'plan',goal:'work'});event('agent.yield',{child_session_id:'C',kind:'budget'});
  const confirmations=[];vscode.window.showWarningMessage=()=>new Promise(r=>confirmations.push(r));
  let count=0;t.mock.method(globalThis,'fetch',async()=>{count++;return new Response(JSON.stringify({accepted:true}));});
  const button=[...menuButtons(dom)].find(x=>x.textContent==='Continue');button.click();button.click();
  confirmations[0]('Confirm');await tick();confirmations[1]('Confirm');await tick();assert.equal(count,1);assert.equal(b.state.children.get('C').state,'budget');
});
test('S2.3 hanging terminal metadata GET times out and releases reconciliation', async t=>{
  const {b,event,tick}=fullChat(t);b.state.session='P';b.scheduleChildRead=()=>{};
  event('subagent.spawned',{parent_session_id:'P',child_session_id:'C',agent:'plan',goal:'work'});
  let signal;t.mock.method(globalThis,'fetch',(_url,init)=>{signal=init.signal;return new Promise((_resolve,reject)=>signal.addEventListener('abort',()=>reject(new Error('aborted'))));});
  event('session.end',{child_session_id:'C'});
  await new Promise(r=>setTimeout(r,2100));await tick();assert.equal(signal.aborted,true);assert.equal(b.childReconciliations.size,0);
});
test('compaction real host/page starts immediately, survives deferred acceptance, completes and rejects stale ownership',async t=>{
  const {b,event,dom,tick,send}=fullChat(t);b.state.session='P';b.commands.push({name:'compact',description:'Compact',args_hint:''});
  let finish;t.mock.method(globalThis,'fetch',()=>new Promise(r=>finish=r));
  send('/compact focus');assert.match(dom.window.document.querySelector('.compaction-progress').textContent,/Compacting/);assert.equal(dom.window.document.querySelector('.prompt').disabled,false);assert.equal(dom.window.document.querySelector('.stop-btn').hidden,false);assert.equal(dom.window.document.querySelector('.ctx-ring').getAttribute('aria-busy'),'true');
  event('command.result',{name:'compact',operation_id:'C',ok:true,data:{accepted:true,applies:'after_turn'}});
  finish(new Response(JSON.stringify({operation_id:'C',ok:true})));await tick();assert.equal(b.state.compaction.pending,true);
  event('context.compacted',{estimate_before:200,estimate_after:100});assert.equal(dom.window.document.querySelector('.compaction-progress').dataset.pending,'true');
  event('command.result',{name:'compact',operation_id:'C',ok:true,data:{estimate_before:200,estimate_after:100}});assert.equal(dom.window.document.querySelector('.compaction-progress').dataset.pending,'false');assert.equal(dom.window.document.querySelector('.prompt').disabled,false);
  send('/compact');await tick();await b.newConversation();finish(new Response(JSON.stringify({operation_id:'OLD',ok:true})));await tick();assert.equal(dom.window.document.querySelector('.compaction-progress'),null);assert.equal(b.state.compaction,undefined);
});
test('compaction correlated failure replaces progress and frees composer',async t=>{
  const {b,event,dom,tick,send}=fullChat(t);b.state.session='P';b.commands.push({name:'compact',description:'Compact',args_hint:''});
  t.mock.method(globalThis,'fetch',async()=>new Response(JSON.stringify({operation_id:'C',ok:true})));
  send('/compact');await tick();event('command.result',{name:'compact',operation_id:'C',ok:false,error:'Summary unavailable'});
  assert.match(dom.window.document.querySelector('.compaction-progress').textContent,/Summary unavailable/);assert.equal(dom.window.document.querySelector('.prompt').disabled,false);
});
test('compaction pending progress survives recreated host view',async t=>{
  const {b,send,tick}=fullChat(t);b.state.session='P';b.commands.push({name:'compact',description:'Compact',args_hint:''});
  t.mock.method(globalThis,'fetch',async()=>new Response(JSON.stringify({operation_id:'C',ok:true})));
  send('/compact');await tick();
  const messages=[];let receive;
  provider.resolveWebviewView({webview:{cspSource:'test',asWebviewUri:v=>v,postMessage:m=>messages.push(m),onDidReceiveMessage:fn=>{receive=fn;return noopDisposable();}},onDidDispose(){}});
  receive({type:'ready'});assert.equal(messages.find(m=>m.type==='compaction').pending,true);assert.equal(messages.find(m=>m.type==='compaction').operationId,'C');
});
test('R1.1 compaction queues ordinary send and allows help while preventing second compact',async t=>{
  const {b,event,send,tick,dom}=fullChat(t);b.state.session='P';b.commands.push({name:'compact',description:'Compact',args_hint:''});
  b.refreshCommands=async()=>{};
  const calls=[];t.mock.method(globalThis,'fetch',async(url,init)=>{calls.push(url);return new Response(JSON.stringify(url.endsWith('/messages')?{accepted:true}:{operation_id:'C'}));});
  send('/compact');await tick();send('queued input');await tick();assert(calls.some(url=>url.endsWith('/messages')));assert.equal(dom.window.document.querySelector('.prompt').disabled,false);
  b.commands.push({name:'compact',description:'Compact',args_hint:''});await b.runComposerCommand('/help');await assert.rejects(b.runComposerCommand('/compact'),/already pending/);event('command.result',{name:'compact',operation_id:'C',ok:true});
});
test('R1.4 manual compact binds HTTP id before cached results and ignores automatic notices and older completions',async t=>{
  const {b,event,send,tick}=fullChat(t);b.state.session='P';b.commands.push({name:'compact',description:'Compact',args_hint:''});let finish;
  b.fetchContext=async()=>{};b.refreshCommands=async()=>{};
  t.mock.method(globalThis,'fetch',()=>new Promise(r=>finish=r));send('/compact');
  event('command.result',{name:'compact',operation_id:'OTHER',ok:false,error:'unrelated'});assert.equal(b.state.compaction.pending,true);
  event('command.result',{name:'compact',operation_id:'C',ok:true,data:{accepted:true,applies:'after_turn'}});finish(new Response(JSON.stringify({operation_id:'C'})));await tick();assert.equal(b.state.compaction.pending,true);
  event('context.compacted',{estimate_before:50,estimate_after:25});assert.equal(b.state.compaction.pending,true);event('command.result',{name:'compact',operation_id:'C',ok:false,error:'Own failure'});assert.match(b.state.compaction.text,/Own failure/);
  b.commands.push({name:'compact',description:'Compact',args_hint:''});send('/compact again');event('command.result',{name:'compact',operation_id:'C',ok:true});assert.equal(b.state.compaction.pending,true);finish(new Response(JSON.stringify({operation_id:'NEW'})));await tick();assert.equal(b.state.compaction.operationId,'NEW');
});
for(const deferred of [true,false])test(`R1.5 resync republishes ${deferred?'deferred':'executing'} compaction progress`,async t=>{
  const {b,event,send,tick,dom}=fullChat(t);b.state.session='P';b.commands.push({name:'compact',description:'Compact',args_hint:''});t.mock.method(globalThis,'fetch',async()=>new Response(JSON.stringify({operation_id:'C'})));send('/compact');await tick();
  if(deferred)event('command.result',{name:'compact',operation_id:'C',ok:true,data:{accepted:true,applies:'after_turn'}});
  b.handleFrame({id:'',event:'resync'});assert.match(dom.window.document.querySelector('.compaction-progress').textContent,/Compacting/);assert.equal(dom.window.document.querySelector('.compaction-progress').dataset.pending,'true');
});
function focusedKeys(dom) {
  const key = key => {
    const target = dom.window.document.activeElement;
    const event = new dom.window.KeyboardEvent('keydown', { key, bubbles: true, cancelable: true });
    target.dispatchEvent(event);
    if (!event.defaultPrevented && key.length === 1) { target.value += key; target.dispatchEvent(new dom.window.Event('input', { bubbles: true })); }
    if (!event.defaultPrevented && key === 'Backspace') { target.value = target.value.slice(0,-1); target.dispatchEvent(new dom.window.Event('input',{bubbles:true})); }
  };
  return { key, type: text => { for (const character of text) key(character); } };
}
test('R2.1 registered host posts queued message while idle compact HTTP remains pending and preserves its submission lock', async t=>{
  const {b,dom,tick,prompt}=fullChat(t);b.state.session='P';b.refreshCommands=async()=>{};b.commands.push({name:'compact',description:'Compact',args_hint:''});
  const {key,type}=focusedKeys(dom);let compactResponse;let messageResponse;const calls=[];
  t.mock.method(globalThis,'fetch',(url,init)=>{calls.push({url,...init});return new Promise(resolve=>{if(url.endsWith('/commands'))compactResponse=resolve;else messageResponse=resolve;});});
  prompt.focus();type('/compact focus');key('Enter');await tick();assert.equal(calls.length,1);assert.equal(prompt.value,'/compact focus');
  while(prompt.value)key('Backspace');type('queued message');key('Enter');await tick();assert.match(calls[1].url,/\/messages$/);
  compactResponse(new Response(JSON.stringify({operation_id:'C',ok:true})));await tick();assert.equal(dom.window.document.querySelector('.send-btn').disabled,true);
  b.handleFrame({id:'1',event:'',envelope:{seq:1,kind:'command.result',payload:{name:'compact',operation_id:'C',ok:false,error:'Summary refused'}}});await tick();assert.equal(dom.window.document.querySelector('.send-btn').disabled,true);
  messageResponse(new Response(JSON.stringify({accepted:true})));await tick();assert.equal(prompt.value,'');
});
test('R2.2 cancelled selector cannot route slash completion as model selection, including after conversation switch',async t=>{
  const {b,dom,tick,prompt}=fullChat(t);b.state.session='P';b.refreshCommands=async()=>{};
  b.commands.push({name:'compact',description:'Compact',args_hint:''});b.emit({type:'commands',items:b.commands});b.emit({type:'models',items:[{name:'gw/a',gateway:'gw',provider_group:'gw',upstream_id:'a',api:'chat',enabled:true}],locked:false});
  await tick();b.emit({type:'commands',items:[{name:'compact',description:'Compact',args_hint:''}]});
  const {key,type}=focusedKeys(dom);let posts=0;
  t.mock.method(globalThis,'fetch',()=>{posts++;return new Promise(()=>{});});
   const selector=dom.window.document.querySelector('.model-btn');selector.focus();key('Enter');assert.equal(dom.window.document.querySelectorAll('.picker-options [role=option]').length,1);key('Escape');prompt.focus();type('/com');key('Tab');assert.equal(prompt.value,'/compact ');assert.equal(posts,0);
  selector.focus();key('Enter');await b.newConversation();await tick();prompt.focus();while(prompt.value)key('Backspace');type('/com');key('Tab');assert.equal(prompt.value,'/compact ');assert.equal(posts,0);
});
test('R2.3 unknown bare slash reaches registered host validation and retains focused draft',async t=>{
  const {b,dom,tick,prompt}=fullChat(t);b.state.session='P';b.refreshCommands=async()=>{};b.emit({type:'commands',items:b.commands});
  let calls=0;t.mock.method(globalThis,'fetch',()=>{calls++;return new Promise(()=>{});});const {key,type}=focusedKeys(dom);
  prompt.focus();type('/nonexistent');key('ArrowDown');key('Enter');await tick();assert.match(dom.window.document.querySelector('.command-error').textContent,/Unknown command/);assert.equal(prompt.value,'/nonexistent');assert.equal(calls,0);
});
test('target configured default agent, editor creation body, agent switching and layer tooltip use canonical identities',async t=>{
  const {b,dom,tick,event,send}=fullChat(t);b.state.session=undefined;
  const assignments=[{id:'plan',description:'Plan changes',mode:'primary',effective:{model:'omniroute/combo/think',variant:'high',source:'config'}},{id:'build',description:'Build',mode:'all',effective:{model:'direct/model',variant:null,source:'config'}},{id:'child',description:'Child',mode:'subagent',effective:null}];
  const calls=[];t.mock.method(globalThis,'fetch',async(url,init)=>{
    calls.push({url,...init});
    if(url.includes('/agents?'))return new Response(JSON.stringify({default_agent:'plan',agents:assignments}));
    if(url.includes('/layers?'))return new Response(JSON.stringify({layers:[{layer:'reflex',status:'disabled',model:'direct/editor',reason:'wrong API'},{layer:'instinct',status:'usable',model:'omniroute/example/decision-model',variant:null},{layer:'metacognition',status:'usable',model:'omniroute/combo/fast',variant:'low'}]}));
    return new Response(JSON.stringify(url.endsWith('/messages')?{accepted:true}:{session_id:'S'}));
  });
  await b.refreshAssignments();assert.equal(b.state.agent,'plan');assert.equal(dom.window.document.querySelector('.agent-btn .agent-name').textContent,'plan');dom.window.document.querySelector('.agent-btn').click();assert.equal(dom.window.document.querySelectorAll('.agent-row').length,2);dom.window.document.querySelector('.agent-btn').click();
  assert.match(dom.window.document.querySelector('.session-header').title,/FIM.*disabled.*wrong API/);assert.match(dom.window.document.querySelector('.session-header').title,/not network availability/);
  send('hello');await tick();const creation=calls.find(c=>c.url.endsWith('/v1/sessions'));assert.deepEqual(JSON.parse(creation.body),{workspace:process.cwd(),editor:true});
  event('model.changed',{operation_id:'A',reason:'agent',new:{agent:'build',model:'direct/override',gateway:'direct',upstream_id:'override',variant:null,source:'override',variant_source:'override'}});
  assert.equal(b.state.selectedModel,'direct/override');assert.match(dom.window.document.querySelector('.chip-primary').title,/build.*override/);
  event('model.changed',{operation_id:'B',reason:'agent',new:{agent:'plan',model:'omniroute/combo/think',gateway:'omniroute',upstream_id:'combo/think',variant:'high',source:'config',variant_source:'config'}});assert.equal(b.state.selectedModel,'omniroute/combo/think');
  await b.newConversation();assert.equal(b.state.modelOverride,undefined);assert.equal(b.state.agent,'plan');
});
test('target stale agents and layers cannot update replacement conversation',async t=>{
  const {b,dom}=fullChat(t);let finishAgents,finishLayers;b.refreshCommands=async()=>{};
  t.mock.method(globalThis,'fetch',url=>new Promise(resolve=>{if(url.includes('/agents?'))finishAgents=resolve;else finishLayers=resolve;}));
  const pending=b.refreshAssignments().catch(()=>{});await b.newConversation();
  finishAgents(new Response(JSON.stringify({default_agent:'obsolete',agents:[{id:'obsolete',description:'old',mode:'primary',effective:{model:'gw/old',source:'config'}}]})));finishLayers(new Response(JSON.stringify({layers:[{layer:'reflex',status:'disabled',reason:'old reason'}]})));await pending;assert.notEqual(b.state.agent,'obsolete');assert.doesNotMatch(dom.window.document.querySelector('.session-header').title,/old reason/);
});
test('target grouped model picker canonical names collapse and search without choosing headers',async t=>{
  const {b,dom,tick}=fullChat(t);b.state.session='P';b.refreshAssignments=async()=>{};
  const models=[{name:'omniroute/combo/think',gateway:'omniroute',provider_group:'combo',upstream_id:'combo/think',api:'chat',enabled:true},{name:'direct/model',gateway:'direct',provider_group:'direct',upstream_id:'model',api:'chat',enabled:true}];
  b.models=models;b.emit({type:'models',items:models,locked:false});const {key,type}=focusedKeys(dom);dom.window.document.querySelector('.model-btn').focus();key('Enter');
  const groups=[...dom.window.document.querySelectorAll('.picker-group')];assert.deepEqual(groups.map(g=>g.textContent),['direct','omniroute','combo']);
  groups.find(g=>g.textContent==='omniroute').click();assert.equal(dom.window.document.querySelectorAll('.picker-options [role=option]').length,1);
  const search=dom.window.document.querySelector('.command-palette .picker-search');search.focus();type('combo/think');assert.equal(dom.window.document.querySelectorAll('.picker-options [role=option]').length,1);assert.equal(dom.window.document.querySelector('.picker-options [role=option]').title,'omniroute/combo/think');
  let request;t.mock.method(globalThis,'fetch',async(url,init)=>{request=JSON.parse(init.body);return new Response(JSON.stringify({operation_id:'M'}));});key('Enter');await tick();assert.deepEqual(request,{name:'model',arguments:'omniroute/combo/think'});
});
test('target reopened summary restores effective override and blocks stale metadata selection',async t=>{
  const {b,dom,event}=fullChat(t);b.state.session='S';b.refreshAssignments=async()=>{};
  t.mock.method(globalThis,'fetch',async()=>new Response(JSON.stringify({current_seq:3,agent:'plan',model:'gw/saved',variant:'high',source:'override',variant_source:'override'})));
  await b.loadSessionModel('S');assert.equal(b.state.selectedModel,'gw/saved');assert.match(dom.window.document.querySelector('.session-header').title,/gw\/saved.*override/);
  for(let i=0;i<5;i++)event('model.changed',{new:{agent:'build',model:'gw/new',gateway:'gw',upstream_id:'new',variant:null,source:'config',variant_source:'config'}});
  await b.loadSessionModel('S');assert.equal(b.state.selectedModel,'gw/new');
});
test('review1 monotonic identity remains atomic across replay summaries and cached command selection rollback',async t=>{
  const {b,event,dom}=fullChat(t);b.state.session='S';b.refreshAssignments=async()=>{};
  const identity={agent:'plan',model:'gw/current',variant:'high',source:'override',variant_source:'override'};
  t.mock.method(globalThis,'fetch',async()=>new Response(JSON.stringify({...identity,current_seq:10})));
  await b.loadSessionModel('S');
  for(let i=0;i<9;i++)event('model.changed',{new:{agent:'build',model:'gw/old',variant:null,source:'config',variant_source:'config'}});
  event('session.agent_changed',{agent:'build'});assert.equal(b.state.agent,'plan');assert.match(dom.window.document.querySelector('.session-header').title,/plan.*gw\/current.*high.*override/);
  b.state.commandResults.set('old',{operation_id:'old',name:'agent',ok:true,data:{selection:{agent:'build',model:'gw/old',variant:null,source:'config'}}});
  t.mock.method(globalThis,'fetch',async()=>new Response(JSON.stringify({error:'missing'}),{status:404}));await b.openConversation('missing').catch(()=>{});
  assert.equal(b.state.agent,'plan');assert.equal(b.state.selectedModel,'gw/current');
  event('model.changed',{new:{agent:'review',model:'gw/new',variant:'low',source:'config',variant_source:'config'}});
  t.mock.method(globalThis,'fetch',async()=>new Response(JSON.stringify({...identity,current_seq:9})));await b.loadSessionModel('S');assert.equal(b.state.agent,'review');assert.equal(b.state.selectedModel,'gw/new');
});
test('review2 immediate creation omits unselected agent while assignment responses are pending',async t=>{
  const {b,send,tick}=fullChat(t);b.state.session=undefined;let finishAgents,finishLayers;const bodies=[];
  t.mock.method(globalThis,'fetch',(url,init)=>{
    if(url.includes('/agents?'))return new Promise(r=>finishAgents=r);if(url.includes('/layers?'))return new Promise(r=>finishLayers=r);
    if(init.method==='POST')bodies.push(JSON.parse(init.body));return Promise.resolve(new Response(JSON.stringify(url.endsWith('/messages')?{accepted:true}:{session_id:'S'})));
  });
  const loading=b.refreshAssignments().catch(()=>{});send('immediate');await tick();assert.equal(bodies[0].agent,undefined);
  finishAgents(new Response(JSON.stringify({default_agent:'plan',agents:[]})));finishLayers(new Response(JSON.stringify({layers:[]})));await loading;
});
test('an archived conversation the server reports as not promptable opens as read-only history',async t=>{
  const {b,dom,event}=fullChat(t);
  t.mock.method(globalThis,'fetch',async()=>new Response(JSON.stringify({current_seq:10,read_only:true,promptable:false,resume_disabled_reason:'identity unproven',title:'Old history',agent:'plan'})));
  await b.openConversation('archive');
  assert.equal(b.isReadOnly(),true);
  assert.equal(b.state.session,'archive');
  assert.equal(dom.window.document.querySelector('.composer').hidden,true);
  assert.match(dom.window.document.querySelector('.child-header').textContent,/archive/);
  assert.doesNotMatch(dom.window.document.querySelector('.child-header').textContent,/subagent of/);
  event('session.end',{});
  assert.equal(b.state.session,'archive','the end its history replays leaves it an archive');
  assert.equal(b.isReadOnly(),true);
});
test('an archive opens without asking for its context, whose refusal would mark the tab as an error',async t=>{
  const {b,dom,tick}=fullChat(t);delete b.fetchContext;
  const asked=[];
  t.mock.method(globalThis,'fetch',async url=>{asked.push(url);return new Response(JSON.stringify({current_seq:10,read_only:true,promptable:false,resume_disabled_reason:'identity unproven'}));});
  await b.openConversation('archive');await b.fetchContext();await tick();
  assert.equal(asked.some(url=>url.endsWith('/context')),false);
  assert.equal(dom.window.document.querySelector('.status').dataset.state,'ready');
});
test('a subagent session is refused before anything resumes it',async t=>{
  const {b}=fullChat(t);const posts=[];
  t.mock.method(globalThis,'fetch',async(url,init)=>{if(init.method==='POST')posts.push(url);return new Response(JSON.stringify({current_seq:1,parent_session_id:'P',promptable:false}));});
  await assert.rejects(b.openConversation('C'),/Open subagents from their parent/);
  assert.deepEqual(posts,[]);
});
test('review3 archive mode persists on ready and list refresh, inert history and new root lifecycle',async t=>{
  const {b,dom,tick,event}=fullChat(t);let posts=0;
  t.mock.method(globalThis,'fetch',async(_url,init)=>{if(init.method==='POST')posts++;return new Response(JSON.stringify({current_seq:10,read_only:true,resume_disabled_reason:'identity unproven',title:'Old history',agent:'plan',model:'gw/history',source:'config'}));});
  await b.openConversation('archive');assert.equal(posts,0);b.publishSubagents();
  event('permission.requested',{request_id:'R',tool:'bash',agent:'plan',arguments:'{}',reason:'historic'});event('agent.yield',{kind:'budget'});
  b.publishSubagents();assert.equal(dom.window.document.querySelector('.prompt').disabled,true);assert.equal(dom.window.document.querySelector('.agent-btn').disabled,true);assert.equal([...dom.window.document.querySelectorAll('.control-card button')].length,0);assert.match(dom.window.document.querySelector('.child-header').textContent,/archive/);assert.doesNotMatch(dom.window.document.querySelector('.child-header').textContent,/subagent of/);
  delete b.listConversations;
  t.mock.method(globalThis,'fetch',async()=>new Response(JSON.stringify({sessions:[{id:'archive',title:'Old history',read_only:true,promptable:false}]})));
  await b.listConversations();await tick();assert.equal(dom.window.document.querySelector('.prompt').disabled,true);assert.equal(dom.window.document.querySelector('.composer').hidden,true);assert.match(dom.window.document.querySelector('.child-header').textContent,/archive/);assert.equal([...dom.window.document.querySelectorAll('.control-card button')].length,0);
  const messages=[];let receive;provider.resolveWebviewView({webview:{cspSource:'test',asWebviewUri:v=>v,postMessage:m=>messages.push(m),onDidReceiveMessage:fn=>{receive=fn;return noopDisposable();}},onDidDispose(){}});receive({type:'ready'});assert(messages.some(m=>m.type==='viewMode'&&m.readOnly&&m.archiveReason));
  await b.newConversation();assert.equal(b.isReadOnly(),false);assert.equal(b.terminalChild,false);
  assert.equal(dom.window.document.querySelector('.composer').hidden,false);assert.equal(dom.window.document.querySelector('.prompt').disabled,false);assert.equal(dom.window.document.querySelector('.child-header').hidden,true);
});
for(const transition of ['new','saved','restart'])test(`final archive to ${transition} restores visible composer and accepts focused submission`,async t=>{
  const {b,dom,tick,prompt}=fullChat(t);
  b.refreshAssignments=async()=>{};b.refreshCommands=async()=>{};b.fetchModels=async()=>{};b.bootstrapConversations=async()=>{};
  t.mock.method(globalThis,'fetch',async()=>new Response(JSON.stringify({current_seq:1,read_only:true,resume_disabled_reason:'archived identity',title:'Archive'})));
  await b.openConversation('archive');assert.equal(dom.window.document.querySelector('.composer').hidden,true);
  const posts=[];t.mock.method(globalThis,'fetch',async(url,init)=>{
    if(init.method==='POST')posts.push({url,body:JSON.parse(init.body)});
    return new Response(JSON.stringify(url.endsWith('/messages')?{accepted:true}:url.endsWith('/v1/sessions')?{session_id:'saved'}:{current_seq:1,agent:'build',model:'gw/chat',variant:null,source:'config',variant_source:'config',actor_state:'idle'}));
  });
  if(transition==='new')await b.newConversation();
  else if(transition==='saved')await b.openConversation('saved');
  else b.setServerInfo({port:5678,token:'restart'});
  await tick();
  assert.equal(dom.window.document.querySelector('.composer').hidden,false);assert.equal(dom.window.document.querySelector('.child-header').hidden,true);
  if(transition==='restart')b.emit({type:'status',state:'ready'}); // Controlled empty-server bootstrap completion.
  assert.equal(prompt.disabled,false);
  const {key,type}=focusedKeys(dom);prompt.focus();type('ordinary draft');key('Enter');await tick();
  assert(posts.some(post=>post.url.endsWith('/messages')&&post.body.content[0].text==='ordinary draft'));assert.equal(prompt.value,'');
});
for(const variant of ['high','off','inherit'])test(`review4 ${variant} variant-only preview and create wire tri-state`,async t=>{
  const {b,dom,tick,send}=fullChat(t);b.state.session=undefined;b.refreshAssignments=async()=>{};
  b.agents=[{id:'build',description:'Build',mode:'primary',effective:{model:'gw/chat',variant:'low',source:'config',variant_source:'config'}}];b.models=[{name:'gw/chat',gateway:'gw',provider_group:'gw',upstream_id:'chat',api:'chat',variants:['low','high']}];b.state.selectedModel='gw/chat';b.state.selection=b.agents[0].effective;
  b.commands.push({name:'variant',description:'Variant',args_hint:''});const bodies=[];t.mock.method(globalThis,'fetch',async(url,init)=>{if(init.method==='POST')bodies.push(JSON.parse(init.body));return new Response(JSON.stringify(url.endsWith('/messages')?{accepted:true}:{session_id:'S'}));});
  send('/variant '+variant);await tick();assert.match(dom.window.document.querySelector('.session-header').title,variant==='off'?/variant off/:variant==='inherit'?/low/:/high/);send('hello');await tick();assert.equal(bodies[0].model,undefined);assert.equal(bodies[0].variant,variant==='inherit'?undefined:variant==='off'?null:'high');
});
test('review5 hierarchy preserves gateway with collapsed providers and group key actions never select model',async t=>{
  const {b,dom}=fullChat(t);const rows=['a','b'].map(provider=>({name:`gw/${provider}/model`,gateway:'gw',provider_group:provider,upstream_id:`${provider}/model`,api:'chat',enabled:true}));rows.push({name:'direct/model',gateway:'direct',provider_group:'direct',upstream_id:'model',api:'chat',enabled:true});b.emit({type:'models',items:rows,locked:false});
  const {key}=focusedKeys(dom);dom.window.document.querySelector('.model-btn').focus();key('Enter');let requests=0;t.mock.method(globalThis,'fetch',()=>{requests++;return new Promise(()=>{});});
  const group=text=>[...dom.window.document.querySelectorAll('.picker-group')].find(button=>button.textContent===text);
  group('a').click();assert.equal(dom.window.document.querySelectorAll('.picker-options [role=option]').length,2);group('b').click();assert(group('gw'));assert.equal(dom.window.document.querySelectorAll('.picker-options [role=option]').length,1);group('gw').click();assert.equal(group('a'),undefined);assert.equal(group('b'),undefined);
  group('gw').focus();key('Enter');group('gw').click(); // jsdom needs native button activation simulated.
  group('a').focus();key(' ');group('a').click();assert.equal(requests,0);assert.equal([...dom.window.document.querySelectorAll('.picker-group')].filter(button=>button.textContent==='direct').length,1);
});
test('review2 send before endpoint announcement also omits unselected agent',async t=>{
  const {b,send,tick}=fullChat(t);b.endpoint=undefined;b.state.session=undefined;
  let available;b.waitForEndpoint=()=>new Promise(resolve=>available=resolve);const bodies=[];
  t.mock.method(globalThis,'fetch',async(url,init)=>{if(init.method==='POST')bodies.push(JSON.parse(init.body));return new Response(JSON.stringify(url.endsWith('/messages')?{accepted:true}:{session_id:'S'}));});
  send('before announcement');await tick();assert.equal(bodies.length,0);b.endpoint={port:1234,token:'t'};available();await tick();assert.equal(bodies[0].agent,undefined);
});
test('round2 archive terminal flag resets on saved open and restart, rollback restores it and root EOF reconnects',async t=>{
  const {b,dom,tick}=fullChat(t);b.refreshAssignments=async()=>{};b.fetchModels=async()=>{};b.bootstrapConversations=async()=>{};b.refreshCommands=async()=>{};
  t.mock.method(globalThis,'fetch',async()=>new Response(JSON.stringify({current_seq:1,read_only:true,resume_disabled_reason:'old identity',title:'Archive'})));
  await b.openConversation('archive');assert.equal(b.terminalChild,true);
  t.mock.method(globalThis,'fetch',async()=>new Response(JSON.stringify({error:'missing'}),{status:404}));await b.openConversation('missing').catch(()=>{});assert.equal(b.terminalChild,true);assert.equal(b.isReadOnly(),true);assert.match(dom.window.document.querySelector('.child-header').textContent,/archive/);
  let streams=0;delete b.connect;
  t.mock.method(globalThis,'fetch',async(url,init)=>{
    if(url.endsWith('/events')){streams++;return new Response(new ReadableStream({start(controller){init.signal.addEventListener('abort',()=>{try{controller.close();}catch{}});if(streams===1)controller.close();}}));}
    return new Response(JSON.stringify(url.endsWith('/v1/sessions')?{session_id:'saved'}:{current_seq:1,agent:'build',model:'gw/chat',variant:null,source:'config',variant_source:'config',actor_state:'idle'}));
  });
  await b.openConversation('saved');assert.equal(b.terminalChild,false);await new Promise(resolve=>setTimeout(resolve,650));assert(streams>=2);b.abortStream();
  b.terminalChild=true;b.setServerInfo({port:5678,token:'restart'});assert.equal(b.terminalChild,false);b.dispose();await tick();
});
test('an end received live stops reconnecting the stream', async t => {
  const { b, tick, event } = fullChat(t);
  delete b.connect;
  b.fetchContext = async () => {};
  b.refreshCommands = async () => {};
  b.state.session = 'P';
  let streams = 0;
  let controller;
  const encoder = new TextEncoder();
  t.mock.method(globalThis, 'fetch', async url => {
    if (url.endsWith('/events')) {
      streams++;
      return new Response(new ReadableStream({ start(c) { controller = c; } }));
    }
    return new Response(JSON.stringify({ current_seq: 1, actor_state: 'idle' }));
  });
  const streaming = b.connect();
  await tick();
  controller.enqueue(encoder.encode(`id: 7\ndata: ${JSON.stringify({ seq: 7, kind: 'session.end', payload: {} })}\n\n`));
  await tick();
  controller.close();
  await streaming;
  await new Promise(resolve => setTimeout(resolve, 650));
  assert.equal(streams, 1, 'no new stream request after the conversation ended elsewhere');
  assert.equal(b.state.resumeId, 'P');
  b.dispose();
});
test('the message after session.end resumes the conversation before sending', async t => {
  const { b, send, tick, event } = fullChat(t);
  b.state.session = 'P';
  b.refreshCommands = async () => {};
  event('session.end', {});
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (url, init = {}) => {
    if (url.endsWith('/v1/sessions')) { calls.push(['resume', JSON.parse(init.body)]); return new Response(JSON.stringify({ session_id: 'P' })); }
    if (url.endsWith('/messages')) { calls.push(['message']); return new Response(JSON.stringify({ accepted: true })); }
    return new Response(JSON.stringify({ current_seq: 1, actor_state: 'idle' }));
  });
  send('next');
  for (let i = 0; i < 8; i++) await tick();
  assert.deepEqual(calls.map(call => call[0]), ['resume', 'message']);
  assert.deepEqual(calls[0][1], { workspace: process.cwd(), resume: 'P' });
});
for (const ended of [true, false]) test(`a message refused with resume_required resumes the conversation and sends once more, ${ended ? 'its end already received' : 'its end not received'}`, async t => {
  const { b, send, tick, event } = fullChat(t);
  b.state.session = 'P';
  b.refreshCommands = async () => {};
  let resumed = false;
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (url, init = {}) => {
    if (url.endsWith('/v1/sessions')) { resumed = true; calls.push(['resume', JSON.parse(init.body)]); return new Response(JSON.stringify({ session_id: 'P' })); }
    if (url.endsWith('/messages')) {
      calls.push(['message', resumed]);
      if (!resumed) {
        // The server ends the stream before it refuses: the end usually arrives first.
        if (ended) event('session.end', {});
        return new Response(JSON.stringify({ error: 'conversation is stopped; resume it first', reason: 'resume_required' }), { status: 409 });
      }
      return new Response(JSON.stringify({ accepted: true }));
    }
    return new Response(JSON.stringify({ current_seq: 1, actor_state: 'idle' }));
  });
  send('after stop');
  for (let i = 0; i < 12; i++) await tick();
  assert.deepEqual(calls.map(call => call[0]), ['message', 'resume', 'message']);
  assert.deepEqual(calls[1][1], { workspace: process.cwd(), resume: 'P' });
  assert.equal(calls[2][1], true, 'the message is sent only after the resume');
});
for (const [name, answer] of [
  ['refused for another reason', () => new Response(JSON.stringify({ error: 'session is stopping; command rejected' }), { status: 409 })],
  ['whose answer is lost', () => { throw new TypeError('fetch failed'); }],
]) test(`a message ${name} is not sent again and its draft stays`, async t => {
  const { b, send, prompt, tick } = fullChat(t);
  b.state.session = 'P';
  b.refreshCommands = async () => {};
  const posts = [];
  t.mock.method(globalThis, 'fetch', async (url, init = {}) => {
    if (init.method === 'POST') posts.push(url.replace(/^.*\/v1/, ''));
    if (url.endsWith('/messages')) return answer();
    return new Response(JSON.stringify({ session_id: 'P', current_seq: 1, actor_state: 'idle' }));
  });
  send('only once');
  for (let i = 0; i < 12; i++) await tick();
  assert.deepEqual(posts, ['/sessions/P/messages']);
  assert.equal(prompt.value, 'only once');
});
for(const choice of ['high','off'])test(`round2 initial ${choice} variant preview survives async assignment refresh`,async t=>{
  const {b,dom,send,tick}=fullChat(t);b.state.session=undefined;b.models=[{name:'gw/A',gateway:'gw',provider_group:'gw',upstream_id:'A',api:'chat',variants:['high'],defaultVariant:'high'}];b.state.selectedModel='gw/A';b.commands.push({name:'variant',description:'Variant',args_hint:''});
  send('/variant '+choice);await tick();
  t.mock.method(globalThis,'fetch',async url=>new Response(JSON.stringify(url.includes('/agents?')?{default_agent:'build',agents:[{id:'build',description:'Build',mode:'primary',assignment:{model:'gw/A',variant:null,source:'config',variant_source:'config'},effective:{model:'gw/A',variant:null,source:'config',variant_source:'config'}}]}:{layers:[]})));
  await b.refreshAssignments();assert.equal(b.state.selection.variant,choice==='off'?null:'high');assert.match(dom.window.document.querySelector('.session-header').title,/model source: config.*variant source: override/);
});
test('round2 model override inherit uses its model default, assignment null stays explicitly off',async t=>{
  const {b,dom,send,tick}=fullChat(t);b.state.session=undefined;b.commands.push({name:'variant',description:'Variant',args_hint:''});
  b.models=[{name:'gw/A',gateway:'gw',provider_group:'gw',upstream_id:'A',api:'chat',variants:['high'],defaultVariant:'high'},{name:'gw/B',gateway:'gw',provider_group:'gw',upstream_id:'B',api:'chat',variants:['low'],defaultVariant:'low'}];
  const base={model:'gw/A',variant:null,source:'config',variant_source:'config'};b.agents=[{id:'build',description:'Build',mode:'primary',assignment:base,effective:base}];
  t.mock.method(globalThis,'fetch',async url=>new Response(JSON.stringify(url.includes('/agents?')?{default_agent:'build',agents:b.agents}:{layers:[]})));
  await b.refreshAssignments();assert.equal(b.state.selection.variant,null);assert.match(dom.window.document.querySelector('.session-header').title,/variant off/);
  b.emit({type:'models',items:b.models,locked:false});const {key,type}=focusedKeys(dom);dom.window.document.querySelector('.model-btn').focus();key('Enter');type('gw/B');key('Enter');await tick();
  send('/variant inherit');await tick();assert.equal(b.state.selection.model,'gw/B');assert.equal(b.state.selection.variant,'low');assert.match(dom.window.document.querySelector('.session-header').title,/model source: override.*variant source: model_default/);
  await b.refreshAssignments();assert.equal(b.state.selection.variant,'low');
});
test('turn segments preserve step order, tool summaries, folds and visible interruptions', t => {
  const { b, dom } = fullChat(t);
  dom.window.requestAnimationFrame = fn => { fn(); return 1; };
  const emit = data => b.emit(data);
  emit({type:'turnStart',id:'T'});
  emit({type:'delta',id:'T',stepId:'1',text:'Before'});
  emit({type:'tool',id:'T',callId:'a',phase:'start',name:'bash',summary:'bash: work'});
  const group = dom.window.document.querySelector('.tool-group');
  assert.equal(group.open,true);
  assert.match(group.querySelector('summary').textContent,/1 action · ran 1 command · running bash: work/);
  emit({type:'tool',id:'T',callId:'a',phase:'end',name:'bash',summary:'bash: work',ok:false});
  emit({type:'tool',id:'T',callId:'b',phase:'start',name:'read',summary:'read a.rs'});
  assert.match(group.querySelector('summary').textContent,/2 actions · read 1 file · ran 1 command · 1 failed/);
  emit({type:'delta',id:'T',stepId:'2',text:'After'});
  assert.equal(group.open,false);
  assert.deepEqual([...dom.window.document.querySelector('.cognition').children].filter(x=>x.matches('.message-body,.tool-group')).map(x=>x.className),['message-body','tool-group','message-body']);
  assert.deepEqual([...dom.window.document.querySelectorAll('.cognition .message-body')].map(x=>x.textContent),['Before','After']);
  emit({type:'delta',id:'T',stepId:'3',text:'Separate step'});
  assert.equal(dom.window.document.querySelectorAll('.cognition .message-body').length,3);
  emit({type:'tool',id:'T',callId:'c',phase:'start',name:'read',summary:'read b.rs'});
  const chosen = [...dom.window.document.querySelectorAll('.tool-group')].at(-1);
  chosen.querySelector('summary').click();
  const folded = chosen.open;
  emit({type:'tool',id:'T',callId:'c',phase:'end',name:'read',summary:'read b.rs',ok:true});
  emit({type:'turnEnd',id:'T',outcome:'done'});
  assert.equal(chosen.open,folded);
  emit({type:'permission',card:{requestId:'P',agent:'build',tool:'bash',scope:{kind:'folder',value:'.'},reason:'Review',call:'work'}});
  emit({type:'tool',id:'T',callId:'d',phase:'start',name:'read',summary:'read c.rs'});
  const card = dom.window.document.querySelector('.permission-card');
  assert.equal(card.closest('.tool-group'),null);
  assert.ok(card.compareDocumentPosition(dom.window.document.querySelector('.transcript').lastElementChild) & dom.window.Node.DOCUMENT_POSITION_FOLLOWING);
});

test('history tool groups remain closed', t => {
  const { b, dom } = fullChat(t);
  dom.window.dispatchEvent(new dom.window.MessageEvent('message', {data:{type:'history',tab:'main',generation:b.currentGeneration(),items:[{type:'turnStart',generation:b.currentGeneration(),id:'H'},{type:'tool',generation:b.currentGeneration(),id:'H',callId:'a',phase:'start',name:'read',summary:'read a.rs'}]}}));
  assert.equal(dom.window.document.querySelector('.tool-group').open,false);
});

test('a session-end interrupted tool row renders interrupted, not failed, and the turn ends stopped', t => {
  const { b, dom } = fullChat(t);
  dom.window.requestAnimationFrame = fn => { fn(); return 1; };
  const emit = data => b.emit(data);
  emit({type:'turnStart',id:'T'});
  emit({type:'tool',id:'T',callId:'c',phase:'start',name:'bash',summary:'bash sleep 100'});
  const row = dom.window.document.querySelector('.tool-row');
  assert.equal(row.className,'tool-row working');
  assert.equal(row.getAttribute('aria-label'),'Running: bash sleep 100');
  emit({type:'tool',id:'T',callId:'c',phase:'end',name:'bash',summary:'bash sleep 100',interrupted:true});
  assert.equal(row.className,'tool-row interrupted');
  assert.equal(row.querySelector('.tool-mark').textContent,'■');
  assert.equal(row.getAttribute('aria-label'),'Interrupted: bash sleep 100');
  const group = dom.window.document.querySelector('.tool-group');
  assert.match(group.querySelector('summary').textContent,/1 action · ran 1 command · 1 interrupted/);
  assert.ok(!group.querySelector('summary').textContent.includes('failed'));
  emit({type:'turnEnd',id:'T',outcome:'stopped'});
  assert.match(dom.window.document.querySelector('.turn-result').textContent,/Stopped/);
  // A resync gap can replay the turn's own end after the session already
  // settled it: the result row must not duplicate.
  emit({type:'turnEnd',id:'T',outcome:'stopped'});
  assert.equal(dom.window.document.querySelectorAll('.turn-result').length,1);
});

/** The subagent dropdown's buttons; the dropdown is opened first. */
function menuButtons(dom) {
  const d = dom.window.document;
  if (d.querySelector('.sa-menu').hidden) d.querySelector('.chip-more').click();
  return d.querySelectorAll('.child-row button');
}
function fullChat(t, globalState = memento()) {
  const { JSDOM } = require('jsdom');
  const { chatHtml } = require('../out/tests/chatHtml.js');
  const fs = require('node:fs');
  const b = new CognitionBackend(); b.endpoint = { port: 1234, token: 't' };
  b.connect = async () => {}; b.fetchContext = async () => {}; b.listConversations = async () => [];
  b.commands = ['model','agent','variant'].map(name => ({ name, description: name, args_hint: '' }));
  let receive;
  const panels=[];
  const dom = new JSDOM(chatHtml('n','chat.js','chat.css','resource:'), { runScripts: 'outside-only' });
  t.after(() => dom.window.close());
  registerChatView({ extensionUri: 'extension', globalState }, b);
  provider.resolveWebviewView({ webview: { cspSource: 'test', asWebviewUri: value => value,
    postMessage(data) { dom.window.dispatchEvent(new dom.window.MessageEvent('message', { data })); },
    onDidReceiveMessage(listener) { receive = listener; return noopDisposable(); } }, onDidDispose() {} });
  vscode.ViewColumn = {Active:1};
  vscode.window.createWebviewPanel = (_kind,title) => {
    let page;
    const handlers=[];let handler;
    const panel={title, reveal(){}, webview:{cspSource:'test',options:{},asWebviewUri:v=>v,
      set html(value){page=new JSDOM(value,{runScripts:'outside-only'});},
      postMessage(data){page.window.dispatchEvent(new page.window.MessageEvent('message',{data}));},
      onDidReceiveMessage(fn){handler=fn;return noopDisposable();}},
      onDidDispose(fn){handlers.push(fn);return noopDisposable();},
      dispose(){for(const fn of handlers.splice(0))fn();page.window.close();}};
    panels.push({panel,get page(){return page;},send:m=>handler(m)});
    // Start the shipped page once the panel host handler has been registered.
    setImmediate(()=>{page.window.acquireVsCodeApi=()=>({postMessage:m=>handler(m),getState(){},setState(){}});page.window.eval(fs.readFileSync('out/chat.js','utf8'));});
    return panel;
  };
  dom.window.acquireVsCodeApi = () => ({ postMessage: message => receive(message), getState() {}, setState() {} });
  dom.window.eval(fs.readFileSync('out/chat.js','utf8'));
  const prompt = dom.window.document.querySelector('.prompt');
  const send = text => { prompt.value = text; receive({ type: 'send', text, includeContext: false, tab: 'main', generation: b.currentGeneration() }); };
  let seq = 0;
  const event = (kind,payload) => b.handleFrame({ id: String(++seq), event: '', envelope: { seq,kind,payload } });
  const tick = () => new Promise(resolve => setImmediate(resolve));
  return { b, dom, prompt, send, event, tick, panels };
}
test('subagent Stop and Continue confirm, exact bodies, refusals and stale parent controls', async t => {
  const { b,dom,event,tick } = fullChat(t); b.state.session='P'; b.scheduleChildRead=()=>{};
  event('subagent.spawned',{parent_session_id:'P',child_session_id:'C',agent:'build',goal:'work'});
  event('agent.yield',{child_session_id:'C',kind:'budget'});
  let confirmed=0; vscode.window.showWarningMessage=async()=>{confirmed++;return 'Confirm';};
  const calls=[]; t.mock.method(globalThis,'fetch',async(url,init)=>{calls.push({url,...init});return new Response(JSON.stringify({accepted:false,error:'Not parked'}));});
  [...menuButtons(dom)].find(x=>x.textContent==='Continue').click(); await tick();
  assert.equal(confirmed,1); assert.deepEqual(JSON.parse(calls[0].body),{pause_token:null});
  assert.match(calls[0].url,/\/P\/children\/C\/continue$/); assert.match(dom.window.document.querySelector('.child-row').textContent,/Not parked/);
  const token={incarnation:'I',hold_id:'H'};
  event('agent.yield',{child_session_id:'C',kind:'watchdog',details:{pause_token:token}});
  t.mock.method(globalThis,'fetch',async(url,init)=>{calls.push({url,...init});return new Response(JSON.stringify({accepted:true}));});
  [...menuButtons(dom)].find(x=>x.textContent==='Continue').click(); await tick();
  assert.deepEqual(JSON.parse(calls.at(-1).body),{pause_token:null});
  [...menuButtons(dom)].find(x=>x.textContent==='Stop').click(); await tick();
  assert.match(calls.at(-1).url,/\/C\/stop$/); assert.equal(calls.at(-1).body,undefined);
  const old=b.currentGeneration(); await b.newConversation();
  await assert.rejects(b.controlChild('P','C','stop',old),/conversation changed/);
});
test('subagent session list seeds rows, replay preserves terminal states and watchdog resolution', async t => {
  const { b,event,dom,tick } = fullChat(t);b.state.session='P';b.scheduleChildRead=()=>{};
  t.mock.method(globalThis,'fetch',async()=>new Response(JSON.stringify({sessions:[{id:'P',promptable:true},{id:'C',parent_session_id:'P',promptable:false,agent:'plan',child_status:'out_of_steps'}]})));
  delete b.listConversations;await b.listConversations();
  assert.equal(b.state.children.get('C').state,'budget');assert.match((menuButtons(dom),dom.window.document.querySelector('.child-row')).textContent,/Out of steps/);
  const token={incarnation:'I',hold_id:'H'};
  event('agent.yield',{child_session_id:'C',kind:'watchdog',details:{pause_token:token}});
  assert.equal(b.state.children.get('C').state,'watchdog');
  event('command.result',{child_session_id:'C',name:'watchdog',ok:true,data:{resolution:'continued',pause_token:token,message:'Continued'}});
  assert.equal(b.state.children.get('C').state,'running');
  event('subagent.done',{parent_session_id:'P',child_session_id:'C',outcome:'done'});
  event('subagent.spawned',{parent_session_id:'P',child_session_id:'C',agent:'plan',goal:'replayed'});
  assert.equal(b.state.children.get('C').state,'done');
  const old=b.currentGeneration();b.fetchModels=async()=>{};b.bootstrapConversations=async()=>{};b.refreshCommands=async()=>{};
  b.setServerInfo({port:5678,token:'new'});await tick();
  await assert.rejects(b.controlChild('P','C','stop',old),/conversation changed/);
});
for (const early of [true,false]) test(`R3.1 end-to-end failed open unlocks abandoned creation with response ${early ? 'before' : 'after'} rollback`, async t => {
  const { b,send,tick,prompt } = fullChat(t);
  let finishCreate; let finishOpen;
  t.mock.method(globalThis,'fetch',url => new Promise(resolve => {
    if (url.endsWith('/v1/sessions')) finishCreate=resolve;
    else finishOpen=resolve;
  }));
  send('abandoned'); await tick();
  const opening = b.openConversation('missing').catch(() => {});
  await tick();
  if (early) { finishCreate(new Response(JSON.stringify({session_id:'abandoned'}))); await tick(); }
  // Reconciliation retries the missing metadata three times before rollback.
  for (let attempt=0; attempt<3; attempt++) {
    finishOpen(new Response(JSON.stringify({error:'missing'}),{status:404}));
    if (attempt<2) await new Promise(resolve => setTimeout(resolve, 110*(attempt+1)));
  }
  await opening;
  if (!early) { finishCreate(new Response(JSON.stringify({session_id:'abandoned'}))); await tick(); }
  assert.equal(b.state.starting,false);
  t.mock.method(globalThis,'fetch',async url => new Response(JSON.stringify(url.endsWith('/messages') ? {accepted:true} : {session_id:'fresh'})));
  send('fresh'); await tick();
  assert.equal(b.currentConversationId(),'fresh'); assert.equal(prompt.value,'');
});
test('R3.2 end-to-end populated picker locks at nonzero opening generation and unlocks on completion', async t => {
  const { b,dom,tick } = fullChat(t);
  b.models=[{name:'gw/a',gateway:'gw',provider_group:'gw',upstream_id:'a',api:'chat',enabled:true}];
  await b.newConversation();
  const picker=dom.window.document.querySelector('.model-btn');
  assert(b.currentGeneration()>=1); assert.equal(picker.disabled,false);
  // Every read waits here: keeping the last one only left an earlier one unanswered for ever on a
  // slow machine, and GitHub's Windows run hung for 90 minutes (2026-12-25).
  const waiting=[];
  const answer=()=>{for(const resolve of waiting.splice(0))resolve(new Response(JSON.stringify({current_seq:1,model:'a',agent:'build',actor_state:'idle'})));};
  let held=true;
  t.mock.method(globalThis,'fetch',url => url.endsWith('/v1/sessions') ? Promise.resolve(new Response(JSON.stringify({session_id:'B'}))) : new Promise(resolve => {waiting.push(resolve);if(!held)answer();}));
  const opening=b.openConversation('B');
  await tick(); assert.equal(picker.disabled,true);
  held=false; answer();
  await opening; assert.equal(picker.disabled,false);
  await tick();
});
for (const resume of [false,true]) test(`R2.1 end-to-end ordinary ${resume ? 'resume' : 'create'} clears composer at destination generation`, async t => {
  const { b,prompt,send,tick } = fullChat(t); if (resume) b.state.resumeId = 'S';
  t.mock.method(globalThis,'fetch',async url => new Response(JSON.stringify(url.endsWith('/messages') ? { accepted:true } : { session_id:'S' })));
  send('hello'); await tick(); assert.equal(prompt.value,'');
});
test('R2.1 end-to-end first skill HTTP refusal stays inline at destination generation', async t => {
  const { dom,prompt,send,tick } = fullChat(t);
  t.mock.method(globalThis,'fetch',async url => new Response(JSON.stringify(url.endsWith('/messages') ? { error:'Skill disabled' } : { session_id:'S' }), { status:url.endsWith('/messages') ? 400 : 200 }));
  send('/skill review check'); await tick();
  assert.equal(prompt.value,'/skill review check'); assert.match(dom.window.document.querySelector('.command-error').textContent,/Skill disabled/);
});
test('R2.1 end-to-end failed creation reports inline error at destination generation', async t => {
  const { dom,prompt,send,tick } = fullChat(t);
  t.mock.method(globalThis,'fetch',async () => new Response(JSON.stringify({error:'Create refused'}),{status:400}));
  send('hello'); await tick();
  assert.equal(prompt.value,'hello'); assert.match(dom.window.document.querySelector('.command-error').textContent,/Create refused/);
});
for (const opening of [false,true]) test(`R2.2 end-to-end New abandons pending ${opening ? 'opening' : 'creation'} and unlocks picker`, async t => {
  const { b,dom,prompt,send,tick } = fullChat(t); let finish;
  t.mock.method(globalThis,'fetch',() => new Promise(resolve => finish=resolve));
  if (opening) { void b.openConversation('B').catch(() => {}); }
  else send('abandoned');
  await tick(); assert.equal(dom.window.document.querySelector('.model-btn').disabled,true);
  send('/new'); await tick();
  assert.equal(b.state.starting,false);
  finish(new Response(JSON.stringify({ session_id:'old', current_seq:1 }))); await tick();
  t.mock.method(globalThis,'fetch',async url => new Response(JSON.stringify(url.endsWith('/messages') ? { accepted:true } : { session_id:'fresh' })));
  send('fresh'); await tick(); assert.equal(prompt.value,''); assert.equal(b.currentConversationId(),'fresh');
});
test('R2.2 end-to-end restart abandons pending creation', async t => {
  const { b,send,tick,prompt } = fullChat(t); let finish;
  t.mock.method(globalThis,'fetch',() => new Promise(resolve => finish=resolve));
  send('abandoned'); await tick();
  b.fetchModels = async () => {}; b.bootstrapConversations = async () => {}; b.refreshCommands = async () => {};
  b.setServerInfo({port:5678,token:'new'});
  assert.equal(b.state.starting,false);
  finish(new Response(JSON.stringify({session_id:'old'}))); await tick();
  t.mock.method(globalThis,'fetch',async url => new Response(JSON.stringify(url.endsWith('/messages') ? {accepted:true} : {session_id:'fresh'})));
  send('fresh'); await tick(); assert.equal(prompt.value,'');
});
test('R2.3 end-to-end newer refused model relinquishes existing pending switch before HTTP', async t => {
  const { b,send,event,tick,dom } = fullChat(t); b.state.session='A';
  b.state.pendingModel={name:'old',operationId:'OLD'}; b.emit({type:'modelPending',name:'old'});
  let finish; t.mock.method(globalThis,'fetch',() => new Promise(resolve => finish=resolve));
  send('/model next'); assert.equal(dom.window.document.querySelector('.pending-model').textContent,'');
  event('command.result',{name:'model',operation_id:'NEW',ok:false,error:'refused'});
  finish(new Response(JSON.stringify({operation_id:'NEW'}))); await tick();
  assert.equal(b.state.pendingModel,undefined); assert.equal(dom.window.document.querySelector('.pending-model').textContent,'');
});
test('R2.4 end-to-end failed open restores outstanding model command ownership', async t => {
  const { b,send,event,tick,dom } = fullChat(t); b.state.session='A';
  let finish; t.mock.method(globalThis,'fetch',url => url.endsWith('/commands') ? new Promise(resolve => finish=resolve) : Promise.resolve(new Response(JSON.stringify({error:'missing'}),{status:404})));
  send('/model next'); const opening=b.openConversation('B').catch(() => {}); await opening;
  event('command.result',{name:'model',operation_id:'M',ok:true,data:{accepted:true,applies:'after_turn'}});
  finish(new Response(JSON.stringify({operation_id:'M'}))); await tick();
  assert.equal(b.state.pendingModel.name,'next'); assert.match(dom.window.document.querySelector('.pending-model').textContent,/next/);
});

test("R1 skill confirms permission cancellation before submission without editor context", async () => {
  let receive; let submitted = 0; let confirms = 0;
  vscode.window.showWarningMessage = async () => { confirms++; return "Send anyway"; };
  Object.defineProperty(vscode.window, "activeTextEditor", { configurable: true, get() { throw new Error("No editor context for skills"); } });
  const backend = { isReadOnly: () => false, captureOperation: () => ({ owner: {}, generation: 2 }), ownsOperation: () => true, currentGeneration: () => 2, currentConversationId: () => "S", subscribe: () => () => {}, hasOpenPermissions: () => true,
    runComposerCommand: async () => { assert.equal(confirms, 1); submitted++; return false; } };
  registerChatView({ extensionUri: "extension", globalState: memento() }, backend);
  provider.resolveWebviewView({ webview: { cspSource: "test", asWebviewUri: value => value, postMessage() {}, onDidReceiveMessage(listener) { receive = listener; return noopDisposable(); } }, onDidDispose() {} });
  receive({ type: "send", text: "/skill review check", tab: "main", generation: 2, includeContext: true });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(submitted, 1);
  delete vscode.window.activeTextEditor;
});

test("host routes slash commands before editor context or permission confirmation", async () => {
  let receive;
  let contextReads = 0;
  let command;
  Object.defineProperty(vscode.window, "activeTextEditor", { configurable: true, get() { contextReads++; throw new Error("Editor must not be read"); } });
  const backend = {
    isReadOnly: () => false,
    captureOperation: () => ({ owner: {}, generation: 2 }), ownsOperation: () => true,
    currentGeneration: () => 2,
    subscribe: () => () => {},
    currentConversationId: () => "S",
    runComposerCommand: async (text, generation) => { command = { text, generation }; return false; },
    hasOpenPermissions: () => { throw new Error("Commands do not cancel permissions"); },
  };
  registerChatView({ extensionUri: "extension", globalState: memento() }, backend);
  provider.resolveWebviewView({ webview: { cspSource: "test", asWebviewUri: value => value, postMessage() {}, onDidReceiveMessage(listener) { receive = listener; return noopDisposable(); } }, onDidDispose() {} });
  receive({ type: "send", text: "/context", includeContext: true, tab: "main", generation: 2 });
  await Promise.resolve(); await Promise.resolve();
  assert.deepEqual(command, { text: "/context", generation: 2 });
  assert.equal(contextReads, 0);
  delete vscode.window.activeTextEditor;
});

test("an MCP App opens for the conversation on screen, whatever session the page names", async () => {
  let receive, inPanel;
  const posted = [];
  const called = [];
  const backend = {
    currentGeneration: () => 2,
    currentConversationId: () => "S",
    subscribe: () => () => {},
    mcpAppFrame: async () => "http://127.0.0.1:4321/mcp-app/x",
    callMcpTool: async (...args) => { called.push(args); return {}; },
  };
  const createWebviewPanel = vscode.window.createWebviewPanel;
  vscode.window.createWebviewPanel = () => ({
    webview: { postMessage: async message => posted.push(message), onDidReceiveMessage(listener) { inPanel = listener; return noopDisposable(); } },
    reveal() {}, onDidDispose() {},
  });
  try {
    registerChatView({ extensionUri: "extension", globalState: memento() }, backend);
    provider.resolveWebviewView({ webview: { cspSource: "test", asWebviewUri: value => value, postMessage() {}, onDidReceiveMessage(listener) { receive = listener; return noopDisposable(); } }, onDidDispose() {} });
    receive({ type: "openMcpApp", tab: "main", generation: 2, app: { sessionId: "other", callId: "c", server: "draw", tool: "show", html: "<p>" } });
    await new Promise(resolve => setImmediate(resolve));
    await inPanel({ type: "rpc", id: 1, method: "tools/call", params: { name: "save", arguments: {} } });
    assert.deepEqual(called, [["S", "draw", "save", {}, undefined]]);
  } finally { vscode.window.createWebviewPanel = createWebviewPanel; }
});

test("late-created and recreated views receive current session identity before replay", () => {
  let cancelled = 0;
  const backend = {
    currentContext: () => ({ incarnation: "I", revision: 3, estimate_total: 42 }),
    publishSubagents() {},
    publishCompaction() {},
    refreshAssignments: async()=>{},
    currentGeneration: () => 1,
    refreshCommands: async () => {},
    resumePermissionReads: () => {},
    currentConversationId: () => "already-open",
    history: () => [{ type: "pause", id: "P", kind: "budget", text: "Out of steps" }],
    subscribe: () => () => {},
    cancelPermissionReads: () => { cancelled++; },
  };
  registerChatView({ extensionUri: "extension", globalState: memento() }, backend);
  for (let i = 0; i < 2; i++) {
    const messages = [];
    let receive;
    let dispose;
    provider.resolveWebviewView({
      webview: {
        cspSource: "test", asWebviewUri: value => value,
        postMessage(message) { messages.push(message); },
        onDidReceiveMessage(listener) { receive = listener; return noopDisposable(); },
      },
      onDidDispose(listener) { dispose = listener; },
    });
    receive({ type: "ready" });
    assert.deepEqual(messages.find(m => m.type === "tabs"), { type: "tabs", tabs: [{ id: "main", title: "Conversation", sessionId: "already-open" }], active: "main" });
    const tabbed = messages.filter(m => m.tab === "main");
    assert.deepEqual(tabbed[0], { type: "conversationOpened", id: "already-open", title: "Conversation", generation: 1, tab: "main" });
    assert.equal(tabbed[1].type, "history");
    assert.deepEqual(tabbed[2], { type: "usage", snapshot: backend.currentContext(), generation: 1, tab: "main" });
    dispose();
  }
  assert.equal(cancelled, 2);
});

test("favorite models: the host stores them in globalState, shares them with every view and ignores bad input", async () => {
  const state = memento({ "withnav.favoriteModels": ["kept/model", 7, null] });
  const backend = { currentGeneration: () => 1, currentConversationId: () => "S", subscribe: () => () => {}, currentContext: () => undefined,
    publishSubagents() {}, publishCompaction() {}, refreshAssignments: async () => {}, refreshCommands: async () => {}, resumePermissionReads() {}, cancelPermissionReads() {}, history: () => [] };
  registerChatView({ extensionUri: "extension", globalState: state }, backend);
  const open = () => {
    const messages = []; let receive;
    provider.resolveWebviewView({ webview: { cspSource: "test", asWebviewUri: value => value, postMessage(m) { messages.push(m); }, onDidReceiveMessage(l) { receive = l; return noopDisposable(); } }, onDidDispose() {} });
    return { messages, receive, favorites: () => messages.filter(m => m.type === "favorites") };
  };
  const first = open(); const second = open();
  first.receive({ type: "ready" });
  assert.deepEqual(first.favorites().at(-1), { type: "favorites", items: ["kept/model"] }, "non-strings are dropped on read");
  first.receive({ type: "toggleFavorite", name: "gw/a" });
  assert.deepEqual(state.get("withnav.favoriteModels"), ["kept/model", "gw/a"]);
  assert.deepEqual(first.favorites().at(-1).items, ["kept/model", "gw/a"]);
  assert.deepEqual(second.favorites().at(-1).items, ["kept/model", "gw/a"], "another view sees the change");
  first.receive({ type: "toggleFavorite", name: "kept/model" });
  assert.deepEqual(state.get("withnav.favoriteModels"), ["gw/a"]);
  first.receive({ type: "toggleFavorite", name: 5 });
  first.receive({ type: "toggleFavorite", name: "" });
  first.receive({ type: "toggleFavorite", name: "x".repeat(1000) });
    assert.deepEqual(state.get("withnav.favoriteModels"), ["gw/a"], "bad names change nothing");
  second.receive({ type: "ready" });
  assert.deepEqual(second.favorites().at(-1).items, ["gw/a"], "a recreated view starts from the stored list");
});

test("favorite models reach a subagent panel too", async t => {
  const state = memento({ "withnav.favoriteModels": ["gw/a"] });
  const { b, event, dom, tick, panels } = fullChat(t, state);
  b.state.session = "P"; b.scheduleChildRead = () => {};
  event("subagent.spawned", { parent_session_id: "P", child_session_id: "C", agent: "plan", goal: "work" });
  t.mock.method(globalThis, "fetch", async () => new Response(JSON.stringify({ parent_session_id: "P", promptable: false, child_status: "done", agent: "plan" })));
  dom.window.document.querySelector(".chip-sub").click(); await tick(); await tick();
  assert.equal(panels.length, 1);
  await tick();
  const seen = [];
  const original = panels[0].panel.webview.postMessage;
  panels[0].panel.webview.postMessage = data => { seen.push(data); original(data); };
  panels[0].send({ type: "ready", generation: b.currentGeneration() });
  assert.deepEqual(seen.find(m => m.type === "favorites")?.items, ["gw/a"]);
  panels[0].panel.dispose();
});

test("pending images from the webview are checked before anything is decoded", () => {
  const { pendingImages } = require("../out/tests/chatView.js");
  const ok = { name: "shot.png", data: "iVBORw0KGgo=" };
  assert.deepEqual(pendingImages(undefined), []);
  assert.deepEqual(pendingImages([ok]), [ok]);
  for (const bad of [
    "nope",
    [{ name: 3, data: "AAAA" }],
    [{ name: "x".repeat(256), data: "AAAA" }],
    [{ name: "a.png", data: "" }],
    [{ name: "a.png", data: "not base64!" }],
    [{ name: "a.png", data: "A".repeat(6_000_000) }],
    Array.from({ length: 9 }, () => ok),
  ]) {
    assert.throws(() => pendingImages(bad));
  }
});

test("host echoes the webview submission id in its send result, accepted or failed", async () => {
  let receive; const posted = []; const operations = [];
  const backend = { isReadOnly: () => false, captureOperation: () => ({ owner: {}, generation: 2 }), ownsOperation: () => true, currentGeneration: () => 2, currentConversationId: () => "S", subscribe: () => () => {}, hasOpenPermissions: () => false,
    runComposerCommand: async (text, _generation, operation) => { operations.push(operation); if (text.includes("fail")) throw new Error("refused"); return false; } };
  registerChatView({ extensionUri: "extension", globalState: memento() }, backend);
  provider.resolveWebviewView({ webview: { cspSource: "test", asWebviewUri: value => value, postMessage(message) { posted.push(message); }, onDidReceiveMessage(listener) { receive = listener; return noopDisposable(); } }, onDidDispose() {} });
  receive({ type: "send", text: "/skill review check", tab: "main", generation: 2, submission: 4 });
  receive({ type: "send", text: "/skill review fail", tab: "main", generation: 2, submission: 5 });
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(operations.map(operation => operation.submission), [4, 5], "deferred skill results can name their submission");
  assert.deepEqual(posted.filter(message => message.type === "sendResult").map(message => [message.submission, message.accepted]), [[4, false], [5, false]]);
});

/** The shipped composer of `fullChat` with a FileReader the test settles by hand. */
function imageComposer(dom) {
  const d = dom.window.document;
  const readers = [];
  dom.window.FileReader = class {
    readAsDataURL(file) { this.file = file; readers.push(this); }
    load() { this.result = `data:image/png;base64,${Buffer.from(this.file.name).toString('base64')}`; this.onload(); }
  };
  const paste = names => {
    const event = new dom.window.Event('paste', { bubbles: true, cancelable: true });
    Object.defineProperty(event, 'clipboardData', { value: { files: names.map(name => new dom.window.File(['x'], name, { type: 'image/png' })) } });
    d.querySelector('.prompt').dispatchEvent(event);
  };
  const submit = () => d.querySelector('.composer').dispatchEvent(new dom.window.Event('submit', { bubbles: true, cancelable: true }));
  const chips = () => [...d.querySelectorAll('.pending-image')].map(chip => chip.firstChild.textContent.split(' · ')[0]);
  const refusals = () => [...d.querySelectorAll('.image-refusal')].map(item => item.firstChild.textContent);
  return { d, readers, paste, submit, chips, refusals };
}

/** A cognition server that stores PNG bytes and refuses the files named in `refused`. */
function imageServer(t, refused) {
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (url, init = {}) => {
    calls.push({ url, body: init.body });
    if (url.includes('/attachments?')) {
      const name = decodeURIComponent(url.split('name=')[1]);
      if (refused[name]) return new Response(JSON.stringify({ error: refused[name] }), { status: refused[name].startsWith('empty') ? 400 : 415 });
      return new Response(JSON.stringify({ attachment_id: `A-${name}` }));
    }
    if (url.endsWith('/messages')) return new Response(JSON.stringify({ accepted: true }));
    return new Response(JSON.stringify({ session_id: 'S' }));
  });
  return calls;
}
const UNSUPPORTED = 'unsupported image type (unrecognised file type): attach a PNG, JPEG, GIF, WebP or SVG file';

test('a refused upload is named in a lasting refusal, posts no message and keeps the draft and the images', async t => {
  const { dom, prompt, tick } = fullChat(t);
  const { readers, paste, submit, chips, refusals } = imageComposer(dom);
  const calls = imageServer(t, { 'notimage.png': UNSUPPORTED });
  paste(['img1.png', 'notimage.png']); readers.forEach(reader => reader.load());
  prompt.value = 'E2'; submit();
  for (let i = 0; i < 5; i++) await tick();
  assert.equal(calls.filter(call => call.url.endsWith('/messages')).length, 0, 'no message names an image the server refused');
  assert.deepEqual(refusals(), [`notimage.png was refused: ${UNSUPPORTED}`]);
  assert.deepEqual(chips(), ['img1.png', 'notimage.png']);
  assert.equal(prompt.value, 'E2');
  prompt.dispatchEvent(new dom.window.Event('input', { bubbles: true }));
  assert.deepEqual(refusals(), [`notimage.png was refused: ${UNSUPPORTED}`], 'typing does not hide which file was refused');
  // Removing the refused file and sending again reuses the stored valid image.
  dom.window.document.querySelectorAll('.pending-image-remove')[1].click();
  submit();
  for (let i = 0; i < 5; i++) await tick();
  const messages = calls.filter(call => call.url.endsWith('/messages'));
  assert.equal(messages.length, 1);
  assert.deepEqual(JSON.parse(messages[0].body).content, [{ type: 'text', text: 'E2' }, { type: 'image', attachment_id: 'A-img1.png' }]);
  assert.equal(calls.filter(call => call.url.includes('name=img1.png')).length, 1, 'the stored image is not uploaded twice');
  assert.deepEqual(chips(), []);
});

test('every refused upload of a batch is named, and none is sent', async t => {
  const { dom, prompt, tick } = fullChat(t);
  const { readers, paste, submit, refusals } = imageComposer(dom);
  const calls = imageServer(t, { 'a.png': UNSUPPORTED, 'b.png': 'empty file' });
  paste(['a.png', 'ok.png', 'b.png']); readers.forEach(reader => reader.load());
  prompt.value = 'two bad'; submit();
  for (let i = 0; i < 5; i++) await tick();
  assert.deepEqual(refusals(), [`a.png was refused: ${UNSUPPORTED}`, 'b.png was refused: empty file']);
  assert.equal(calls.filter(call => call.url.endsWith('/messages')).length, 0);
  assert.equal(prompt.value, 'two bad');
});

test('the image chooser selects many images, reads only what fits and names what it skipped', async t => {
  const { dom, tick } = fullChat(t);
  const { d, chips, refusals } = imageComposer(dom);
  const uri = name => ({ scheme: 'file', path: `/pics/${name}`, fsPath: `/pics/${name}` });
  const sizes = { 'empty.png': 0, 'big.png': 5_000_000 };
  const read = [];
  vscode.workspace.fs = {
    stat: async target => ({ type: 1, size: sizes[target.path.split('/').pop()] ?? 4 }),
    readFile: async target => { read.push(target.path.split('/').pop()); return new Uint8Array([137, 80, 78, 71]); },
  };
  const names = ['a.png', 'empty.png', 'big.png', 'b.png', 'c.png', 'd.png', 'e.png', 'f.png', 'g.png', 'h.png', 'i.png'];
  let options;
  vscode.window.showOpenDialog = async value => { options = value; return names.map(uri); };
  const chooser = d.querySelector('.image-btn');
  chooser.click();
  for (let i = 0; i < 10; i++) await tick();
  assert.equal(options.canSelectMany, true);
  assert.deepEqual(options.filters, { Images: ['png', 'jpg', 'jpeg', 'gif', 'webp', 'svg'] });
  assert.deepEqual(read, ['a.png', 'b.png', 'c.png', 'd.png', 'e.png', 'f.png', 'g.png', 'h.png'], 'empty, too large and over-limit files are not read');
  assert.deepEqual(chips(), ['a.png', 'b.png', 'c.png', 'd.png', 'e.png', 'f.png', 'g.png', 'h.png']);
  assert.deepEqual(refusals(), ['A message carries at most 8 images; not attached: i.png.', 'empty.png is empty.', 'big.png is too large to attach.']);
  // Cancelling the dialog attaches nothing and frees the control.
  vscode.window.showOpenDialog = async () => undefined;
  d.querySelectorAll('.pending-image-remove')[0].click();
  chooser.click();
  for (let i = 0; i < 5; i++) await tick();
  assert.equal(chooser.disabled, false);
  assert.equal(chips().length, 7);
});

test('a server failure after a refused upload keeps the refused file named and reports the failure', async t => {
  const { dom, prompt, tick } = fullChat(t);
  const { readers, paste, submit, chips, refusals } = imageComposer(dom);
  const calls = [];
  t.mock.method(globalThis, 'fetch', async (url, init = {}) => {
    calls.push(url);
    if (url.includes('name=bad.png')) return new Response(JSON.stringify({ error: UNSUPPORTED }), { status: 415 });
    if (url.includes('name=ok.png')) return new Response(JSON.stringify({ error: 'temporarily unavailable' }), { status: 503 });
    if (url.includes('/attachments?')) return new Response(JSON.stringify({ attachment_id: 'A' }));
    if (url.endsWith('/messages')) return new Response(JSON.stringify({ accepted: true }));
    return new Response(JSON.stringify({ session_id: 'S' }));
  });
  paste(['bad.png', 'ok.png', 'later.png']); readers.forEach(reader => reader.load());
  prompt.value = 'mixed'; submit();
  for (let i = 0; i < 5; i++) await tick();
  assert.deepEqual(refusals(), [`bad.png was refused: ${UNSUPPORTED}`], 'only the file the server judged is named as refused');
  assert.match(dom.window.document.querySelector('.command-error').textContent, /temporarily unavailable/);
  assert.equal(calls.some(url => url.includes('name=later.png')), false, 'the send stops at the server failure');
  assert.equal(calls.some(url => url.endsWith('/messages')), false);
  assert.deepEqual(chips(), ['bad.png', 'ok.png', 'later.png']);
  assert.equal(prompt.value, 'mixed');
});

test('the host refuses a chooser request whose capacity is not a whole number of images', async t => {
  const { b, dom, tick } = fullChat(t);
  let opened = 0;
  vscode.window.showOpenDialog = async () => { opened++; return []; };
  const d = dom.window.document;
  // The shipped page always asks with a valid room; a forged one must not open an unbounded read.
  const receiveHost = d.defaultView.acquireVsCodeApi().postMessage;
  for (const room of [NaN, Infinity, -1, 9, 2.5]) receiveHost({ type: 'pickImages', request: 99, room, tab: 'main', generation: b.currentGeneration() });
  await tick();
  assert.equal(opened, 0);
  receiveHost({ type: 'pickImages', request: 100, room: 8, tab: 'main', generation: b.currentGeneration() });
  await tick();
  assert.equal(opened, 1);
});
