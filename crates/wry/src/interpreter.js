function gloryWry(config, factories) {
  "use strict";
  const {createLayers, createKeyboard, createFiles, createPlots, createMotion, createRichEditor} = factories;
  if (window !== window.top) return;
  const entries = new Map(), owners = new WeakMap(), displayOwners = new WeakMap(), declarations = new Map(), planDeclarations = new Map();
  const mediaEntries = new Set();
  const encoder = new TextEncoder();
  // UTF-8 uses between one and three bytes per UTF-16 code unit.
  const exceedsBytes = (text, limit) => text.length > limit ||
    (text.length * 3 > limit && encoder.encode(text).length > limit);
  let root, stopped = false, sequence = 0n;
  const post = payload => {
    if (stopped) return;
    const message = JSON.stringify({v: config.v, session: config.session, ...payload});
    if (exceedsBytes(message, config.maxIpcBytes)) {
      window.ipc.postMessage(JSON.stringify({v:config.v,session:config.session,type:"fault",message:"IPC byte budget"}));
      stopped = true;
      return;
    }
    window.ipc.postMessage(message);
  };
  const fault = error => { post({type:"fault",message:String(error).slice(0,2048)}); stopped = true; };
  // Chromium/WebView2 dispatches a window ErrorEvent when ResizeObserver defers
  // shallow notifications to the next frame; DOM state and batch order remain intact.
  const benignWindowError = e => (e?.target && e.target !== window) ||
    (typeof e?.message === "string" && /^ResizeObserver loop\b/i.test(e.message));
  window.addEventListener("error",e=>{ if(!benignWindowError(e)) fault(e.message || "WebView script error"); });
  window.addEventListener("unhandledrejection",e=>fault(e.reason));
  const get = id => { const e=entries.get(id); if (!e) throw Error("unknown node " + id); return e; };
  const main = e => e.parts.get("main");
  const control = e => e.parts.get(e.control || "main");
  const alive = e => !!(e.start.isConnected && !main(e)?.closest?.("[inert],[data-gly-hidden]"));
  // Only one text proposal per editor crosses IPC at a time. Native edits may
  // continue locally; retain a dirty bit, not a history of values or revisions.
  const editing = new Set(), deferred = [];
  let deferredBytes=0;
  const event = (e,value) => {
    if(value.kind==="value" || value.kind==="input_edit") {
      if(e.proposal) { e.dirty=true; return; }
      e.proposal=value.kind==="input_edit" ? value.edit : value;
      e.dirty=false; editing.add(e);
    } else if(value.kind==="rich_edit") {
      editing.add(e);
    } else if(editing.size && ["rich_command","activate","display_click","commit","keyboard","key_binding","tags","form_submit","form_reset","focus"].includes(value.kind)) {
      const bytes=encoder.encode(JSON.stringify(value)).length;
      if(deferred.length>=128 || deferredBytes+bytes>config.maxDeferredBytes) throw Error("pending input action budget");
      deferredBytes+=bytes; deferred.push({e,value,bytes}); return;
    }
    post({type:"event",node:e.id,event:value});
  };
  function flushActions() {
    while(!editing.size && deferred.length) {
      const {e,value,bytes}=deferred.shift();
      deferredBytes-=bytes;
      if(!entries.has(e.id) || !alive(e)) continue;
      if(value.kind==="rich_command") value.revision=e.revision;
      if(value.kind==="commit") {
        if(readValue(e)!==value.value) continue;
        value.revision=e.revision;
      }
      if(value.kind==="tags") {
        if(value.data.value!==undefined && readValue(e)!==value.data.value) continue;
        value.revision=e.revision;
      }
      event(e,value);
    }
  }
  function inputDone(command) {
    const e=entries.get(command.id);
    if(e?.edit==="Rich") { editing.delete(e);return rich.done(e,command); }
    if(!e || !e.proposal) return;
    const proposal=e.proposal, dirty=e.dirty;
    e.proposal=null; e.dirty=false; editing.delete(e);
    if(command.retired) return;
    if(command.reset) { e.requested=command.revision; property(e,e.control,"value",command.value); return; }
    if(e.pending!==null && e.composing) return;
    e.revision=command.revision;
    if(dirty && alive(e) && e.interests.has("InputEdit")) {
      sendTextEdit(e);
    } else if(dirty && alive(e) && e.interests.has("ValueChanged")) {
      const value=readValue(e);
      if(value!==proposal.value || e.composing!==proposal.composing)
        event(e,{kind:"value",value,revision:e.revision,composing:e.composing});
    }
  }
  const observed = (e,kind) => {
    for (let current=e;current;current=current.parent ? entries.get(current.parent) : null)
      if (current.interests.has(kind)) return true;
    return false;
  };
  const origin = node => {
    for (let n=node;n && n!==root;n=n.parentNode) { const e=owners.get(n); if(e) return e; }
    return null;
  };
  const displayOrigin = node => {
    for (let n=node;n && n!==root;n=n.parentNode) { const e=displayOwners.get(n); if(e) return e; }
    return null;
  };
  const rich=createRichEditor({main,event,origin,alive});
  const files=createFiles({post,main,origin,alive,enabled:config.files});
  const viewport = element => ({viewport_width:element.clientWidth,viewport_height:element.clientHeight});
  const scroll = e => {
    const element=main(e);
    if (e.interests.has("Scroll") && alive(e))
      event(e,{kind:"scroll",x:element.scrollLeft,y:element.scrollTop,...viewport(element),ack:e.ack});
  };
  const resize = (e,box) => {
    const element=main(e);
    if (!alive(e) || !e.interests.has("Resize")) return;
    const rect=box || element.getBoundingClientRect();
    event(e,{kind:"resize",width:rect.width,height:rect.height,...viewport(element)});
  };
  const observer = new ResizeObserver(records => {
    for (const record of records) {
      const e=owners.get(record.target);
      if(e) {
        const box=record.borderBoxSize?.[0];
        const vertical=getComputedStyle(record.target).writingMode.startsWith("vertical");
        resize(e,box ? {width:vertical?box.blockSize:box.inlineSize,height:vertical?box.inlineSize:box.blockSize}:null);
      }
    }
  });
  const canonical = value => value.replace(/\r\n?/g,"\n").replace(/\0/g,"\ufffd");
  function readValue(e) {
    const input=control(e),raw=input.value,value=canonical(raw);
    if(raw!==value) {
      const selection=typeof input.selectionStart==="number" ? [canonical(raw.slice(0,input.selectionStart)).length,canonical(raw.slice(0,input.selectionEnd)).length,input.selectionDirection] : null;
      input.value=value;
      if(selection) input.setSelectionRange(...selection);
    }
    return value;
  }
  function textSelection(input,limit) {
    const start=input.selectionStart, end=input.selectionEnd;
    if (!Number.isInteger(start) || !Number.isInteger(end) ||
        start<0 || end<start || end>limit) return null;
    return {start,end,direction:input.selectionDirection || "none"};
  }
  function sendTextEdit(e) {
    const limit=Number(main(e).dataset.glyInputEdit), input=control(e);
    if(!limit) {
      if(e.interests.has("ValueChanged")) event(e,{kind:"value",value:readValue(e),revision:e.revision,composing:e.composing});
      return;
    }
    if(!e.interests.has("InputEdit")) return;
    // Preserve the latest beforeinput snapshot while the previous native
    // proposal is awaiting Rust's program barrier.
    if(e.proposal) { e.dirty=true; return; }
    const prior=e.beforeEdit?.revision===e.revision ? e.beforeEdit : null;
    e.beforeEdit=null;
    let edit;
    if(exceedsBytes(input.value, limit)) {
      edit={status:"too_long"};
    } else {
      const value=readValue(e), selection=textSelection(input,value.length);
      edit=selection ? {status:"value",value,selection,before:prior?.selection ?? null,
        intent:prior?.intent ?? "replace",composing:e.composing} : {status:"selection_unavailable"};
    }
    event(e,{kind:"input_edit",edit,revision:e.revision});
  }
  function selectOptions(element, config) {
    function appendOption(parent, entry) {
      const option = document.createElement("option");
      option.dataset.glyOption = entry.key;
      option.textContent = entry.label;
      option.value = entry.value;
      option.disabled = entry.disabled;
      parent.append(option);
    }
    if (config.placeholder !== null) {
      const placeholder = document.createElement("option");
      placeholder.dataset.glyPlaceholder = "";
      placeholder.value = "";
      placeholder.textContent = config.placeholder;
      placeholder.hidden = placeholder.disabled = true;
      element.append(placeholder);
    }
    for (const entry of config.entries) {
      if (entry.divider === true) { element.append(document.createElement("hr")); continue; }
      if (!entry.options) { appendOption(element, entry); continue; }
      const group = document.createElement("optgroup");
      group.label = entry.label;
      group.disabled = entry.disabled;
      for (const option of entry.options) appendOption(group, option);
      element.append(group);
    }
  }
  function property(e,part,name,value) {
    const element=e.parts.get(part);
    if(name==="richDocument" && e.edit==="Rich") { rich.property(e,value);return; }
    if(name==="value" && e.edit==="Text") {
      value=canonical(value);
      // An echo acknowledges the submitted snapshot. It must not replace newer
      // native typing that is waiting for its own proposal turn.
      if(e.proposal && e.dirty && value===e.proposal.value) {
        e.revision=e.requested; e.pending=null; return;
      }
      if(e.proposal && value!==e.proposal.value) e.dirty=false;
      if(e.composing && readValue(e)!==value) { e.pending=value; return; }
      if(readValue(e)!==value) element.value=value;
      e.revision=e.requested;
      e.pending=null;
    } else if(name==="selectedKeys" && e.edit==="Select") {
      const keys = new Set(value);
      for (const option of element.options) {
        const selected = option.hasAttribute("data-gly-option") ? keys.has(option.dataset.glyOption) : !keys.size;
        option.defaultSelected = selected;
        option.selected = selected;
      }
    } else if(element[name]!==value) element[name]=value;
  }
  function attribute(e,part,name,value) {
    const element=e.parts.get(part);
    if(value===null) element.removeAttribute(name); else element.setAttribute(name,value);
    if (["data-gly-layer","data-gly-focus-scope","data-gly-presence","data-gly-collapse","data-gly-translation"].includes(name))
      layers.track(element);
    if(name==="data-gly-drag-capture" && value===null && drag?.e===e)finishDrag("cancel",drag.x,drag.y);
  }
  function create(command) {
    if(entries.has(command.id)) throw Error("duplicate node");
    const shape=command.shape, park=document.createDocumentFragment();
    const e={id:command.id,parts:new Map(),children:shape.children,control:shape.control,
      edit:shape.edit,prevent:shape.prevent,revision:shape.revision,requested:shape.revision,
      composing:false,pending:null,proposal:null,dirty:false,parent:null,interests:new Set(),park,ack:null};
    for(const piece of shape.pieces) {
      const kind=piece.kind;
      const parent = piece.parent ? e.parts.get(piece.parent) : park;
      const svg = kind.tag === "svg" || parent.namespaceURI === "http://www.w3.org/2000/svg";
      const element = !kind.tag ? document.createTextNode(kind.text) : svg
        ? document.createElementNS("http://www.w3.org/2000/svg",kind.tag) : document.createElement(kind.tag);
      e.parts.set(piece.part,element); owners.set(element,e);
      if(kind.tag) for(const [name,value] of Object.entries(kind.attributes)) element.setAttribute(name,value);
      parent.appendChild(element);
    }
    if(!shape.pieces.length) {
      e.start=document.createComment("glory-group"); e.end=document.createComment("/glory-group");
      park.append(e.start,e.end);
      if (shape.display) {
        if (shape.display.kind === "outlet") {
          e.displayOutlet = { owner: shape.display.owner, slot: shape.display.slot };
        } else if (shape.display.kind === "root") {
          const declId = shape.display.declaration;
          let definition = declarations.get(declId);
          if (shape.display.wire !== null && shape.display.wire !== undefined) {
            const [roots, slots] = JSON.parse(shape.display.wire);
            definition = { roots, slots, references: 0 };
            declarations.set(declId, definition);
          }
          if (!definition) throw Error("missing display declaration");
          definition.references++;
          const buildNode = raw => {
            if (raw[0] === 0) return document.createTextNode(canonical(raw[1]));
            if (raw[0] === 2) return document.createComment("gly:slot");
            const el = document.createElement(raw[1]);
            displayOwners.set(el, e);
            for (const [name, value] of raw[2]) el.setAttribute(name, canonical(value));
            for (const child of raw[3]) el.appendChild(buildNode(child));
            return el;
          };
          const roots = definition.roots.map(buildNode);
          const targets = definition.slots.map(([path]) => {
            let node = roots[path[0]];
            for (let j = 1; j < path.length; j++) node = node.childNodes[path[j]];
            if (!node) throw Error("display target shape");
            return node;
          });
          shape.display.values.forEach((value, slot) => {
            const def = definition.slots[slot], target = targets[slot];
            if (def[1] === 0) target.nodeValue = value;
            else if (def[1] === 1) target.setAttribute(def[2], value);
            else if (def[1] === 2) target.setAttribute("data-gly-dclick", String(slot));
            else if (def[1] === 5) target.classList.toggle(def[2], Boolean(value));
          });
          for (const node of roots) park.insertBefore(node, e.end);
          e.display = { declaration: declId, definition, targets };
        } else {
          throw Error("unknown display kind");
        }
      }
    } else { e.start=park.firstChild; e.end=park.lastChild; }
    entries.set(e.id,e);
    if(shape.options) selectOptions(control(e),shape.options);
    for(const piece of shape.pieces) if(piece.kind.tag)
      for(const [name,value] of Object.entries(piece.kind.properties)) property(e,piece.part,name,value);
    const element=main(e);
    layers.track(element);
    if(element?.hasAttribute("data-gly-virtual")) element.setAttribute("data-gly-live","");
    if(element?.tagName==="IMG") {
      const status=loaded => {
        if(alive(e) && e.interests.has("ImageStatus")) event(e,{kind:"image",revision:e.requested,loaded});
      };
      element.addEventListener("load",()=>status(true)); element.addEventListener("error",()=>status(false));
    }
  }
  function createPlan(command) {
    if (command.retire) for (const oldId of command.retire) planDeclarations.delete(oldId);
    let shapes = command.shapes, parents = command.parents;
    if (command.declaration !== null && command.declaration !== undefined) {
      if (shapes) planDeclarations.set(command.declaration, { shapes, parents });
      const cached = planDeclarations.get(command.declaration);
      if (!cached) throw Error("missing plan declaration");
      shapes = cached.shapes;
      parents = cached.parents;
    }
    if (!shapes || !parents || shapes.length !== command.ids.length || parents.length !== command.ids.length)
      throw Error("invalid plan declaration");
    for (let i = 0; i < command.ids.length; i++) {
      create({ id: command.ids[i], shape: shapes[i] });
      const parentIdx = parents[i];
      if (parentIdx !== null && parentIdx !== undefined)
        place({ id: command.ids[i], parent: command.ids[parentIdx], before: null });
    }
  }
  function extract(e) {
    const fragment=document.createDocumentFragment();
    let current=e.start;
    while(current) { const next=current.nextSibling; fragment.appendChild(current); if(current===e.end) break; current=next; }
    return fragment;
  }
  function place(command) {
    const e=get(command.id), parent=command.parent ? get(command.parent) : null;
    let container, before;
    if (e.displayOutlet) {
      if (!parent || parent.id !== e.displayOutlet.owner || !parent.display) throw Error("display outlet owner");
      const slot = e.displayOutlet.slot, def = parent.display.definition.slots[slot], marker = parent.display.targets[slot];
      if (!marker || (def[1] !== 3 && def[1] !== 4)) throw Error("display outlet target");
      container = def[1] === 3 ? marker : marker.parentNode;
      before = command.before ? get(command.before).start : (def[1] === 4 ? marker : null);
    } else {
      container = parent ? (parent.children ? parent.parts.get(parent.children) : parent.end.parentNode) : root;
      before = command.before ? get(command.before).start : (parent && !parent.children ? parent.end : null);
    }
    const connected = e.start.isConnected;
    const focused = connected ? document.activeElement : null;
    const focusEntry = focused && (origin(focused) || displayOrigin(focused));
    const selection = focused && typeof focused.selectionStart === "number"
      ? [focused.selectionStart, focused.selectionEnd, focused.selectionDirection]
      : null;
    const contained = Boolean(focusEntry && contains(e, focused));
    const canMove = connected && container.isConnected && typeof container.moveBefore === "function";
    if (e.start === e.end) {
      let moved = false;
      if (canMove) { try { container.moveBefore(e.start, before); moved = true; } catch (_) {} }
      if (!moved) container.insertBefore(e.start, before);
    } else if (canMove) {
      const nodes = [];
      for (let n = e.start; n; n = n.nextSibling) { nodes.push(n); if (n === e.end) break; }
      for (const node of nodes) {
        if (node === before) continue;
        try { container.moveBefore(node, before); } catch (_) { container.insertBefore(node, before); }
      }
    } else {
      container.insertBefore(extract(e), before);
    }
    if (contained && focused.isConnected && document.activeElement !== focused) {
      focused.focus({preventScroll:true});
      if (selection) focused.setSelectionRange(...selection);
    }
    e.parent=command.parent;
    for(const child of mediaEntries) if(child.mediaSuspended && alive(child) && contains(e,child.start)) {installMedia(child);child.mediaSuspended=false;}
  }
  function contains(e,node) {
    for(let current=e.start;current;current=current.nextSibling) {
      if(current===node || current.contains?.(node)) return true;
      if(current===e.end) break;
    }
    return false;
  }
  function stopMedia(e,remember=false) {
    if(e.localMedia) {
      e.mediaPosition=remember && Number.isFinite(e.localMedia.currentTime) ? e.localMedia.currentTime : 0;
      e.mediaCleanup?.(); e.mediaCleanup=null; e.localMedia.pause?.(); e.localMedia.removeAttribute("src"); e.localMedia.load?.(); e.mediaSurface?.remove(); e.mediaSurface=null; e.localMedia.remove(); e.localMedia=null;
    }
  }
  function installMedia(e) {
    const value=e.mediaConfig;if(!value)return;
    const player=document.createElement(value.kind);
    player.controls=true; player.preload="metadata"; player.autoplay=false;
    player.setAttribute("playsinline",""); player.setAttribute("aria-label",value.title);
    player.style.width="100%"; player.style.maxHeight="480px";
    if(e.mediaPosition>0) player.addEventListener('loadedmetadata',()=>{if(e.localMedia===player && Number.isFinite(player.duration))player.currentTime=Math.min(e.mediaPosition,Math.max(0,player.duration-.1));},{once:true});
    if(value.kind==='img') {
      const container=document.createElement('div');container.className='glory-image-viewer';
      const toolbar=document.createElement('div');toolbar.style.cssText='display:flex;gap:.5em;padding:.5em';
      const surface=document.createElement('div');surface.style.cssText='overflow:auto;max-height:70vh;min-height:120px;position:relative;touch-action:none;cursor:grab';
      const canvas=document.createElement('div');canvas.style.position='relative';
      player.alt=value.title;player.draggable=false;player.style.cssText='display:block;position:absolute;left:50%;top:50%;max-width:none;max-height:none;transform-origin:center';
      let zoom=1,rotation=0;const update=()=>{
        const width=player.naturalWidth,height=player.naturalHeight;if(!width||!height)return;
        const rotated=rotation%180!==0;const rw=rotated?height:width,rh=rotated?width:height;
        const scale=Math.min((surface.clientWidth||640)/rw,Math.max(120,window.innerHeight*.7)/rh)*zoom;
        canvas.style.width=`${rw*scale}px`;canvas.style.height=`${rh*scale}px`;
        player.style.width=`${width*scale}px`;player.style.height=`${height*scale}px`;player.style.transform=`translate(-50%,-50%) rotate(${rotation}deg)`;
        player.dataset.zoom=String(zoom);player.dataset.rotation=String(rotation);
      };
      const control=(label,symbol,run)=>{const button=document.createElement('button');button.type='button';button.textContent=symbol;button.setAttribute('aria-label',label);button.title=label;button.addEventListener('click',run);toolbar.appendChild(button);};
      const change=scale=>{zoom=Math.max(.1,Math.min(8,zoom*scale));update();};
      control('Zoom in','+',()=>change(1.2));control('Zoom out','−',()=>change(1/1.2));control('Rotate image','↻',()=>{rotation=(rotation+90)%360;update();});
      const fit=()=>{zoom=1;rotation=0;update();surface.scrollTo(0,0);};control('Fit image','⊡',fit);
      surface.addEventListener('wheel',event=>{event.preventDefault();change(event.deltaY<0?1.2:1/1.2);},{passive:false});
      surface.addEventListener('dblclick',fit);
      const pointers=new Map();let pinch=0;
      surface.addEventListener('pointerdown',event=>{surface.setPointerCapture(event.pointerId);pointers.set(event.pointerId,{x:event.clientX,y:event.clientY});pinch=0;});
      surface.addEventListener('pointermove',event=>{const before=pointers.get(event.pointerId);if(!before)return;pointers.set(event.pointerId,{x:event.clientX,y:event.clientY});if(pointers.size===2){const [a,b]=[...pointers.values()];const distance=Math.hypot(a.x-b.x,a.y-b.y);if(pinch>0)change(distance/pinch);pinch=distance;}else{surface.scrollLeft-=event.clientX-before.x;surface.scrollTop-=event.clientY-before.y;}});
      for(const kind of ['pointerup','pointercancel','lostpointercapture'])surface.addEventListener(kind,event=>{pointers.delete(event.pointerId);pinch=0;});
      player.addEventListener('load',update);
      // Never mutate observed geometry during ResizeObserver delivery. Only
      // width or actual viewport changes affect fit; image height changes do not
      // recursively schedule themselves.
      let frame=0,lastWidth=-1;
      const schedule=()=>{if(!frame)frame=requestAnimationFrame(()=>{frame=0;if(entries.get(e.id)===e&&e.localMedia===player)update();});};
      const observer=new ResizeObserver(()=>{const width=surface.clientWidth;if(width!==lastWidth){lastWidth=width;schedule();}});
      observer.observe(surface);window.addEventListener('resize',schedule);
      e.mediaCleanup=()=>{observer.disconnect();window.removeEventListener('resize',schedule);if(frame)cancelAnimationFrame(frame);};
      player.src=value.path;canvas.appendChild(player);surface.appendChild(canvas);container.append(toolbar,surface);main(e).appendChild(container);e.mediaSurface=container;e.localMedia=player;
    } else {player.src=value.path;main(e).appendChild(player);e.localMedia=player;}
  }
  function suspend(e) {
    cancelPointerMove(p => contains(e, p.start));
    for(const child of mediaEntries) if(child.localMedia && contains(e,child.localMedia)) {stopMedia(child,true);child.mediaSuspended=true;}
    const focused=origin(document.activeElement);
    if(focused && contains(e,document.activeElement)) {
      if(focused.composing) {
        focused.composing=false;
        if(focused.edit==="Rich") {
          if(focused.richPending) {const pending=focused.richPending;focused.richPending=null;rich.property(focused,pending);}
          focused.revision=focused.requested;
        } else if(focused.pending!==null) property(focused,focused.control,"value",focused.pending);
        event(focused,{kind:"composition",active:false});
      }
      control(focused).blur();
    } else if(displayOrigin(document.activeElement) && contains(e,document.activeElement)) {
      document.activeElement.blur?.();
    }
    e.park.appendChild(extract(e));
  }
  async function query(command) {
    let value=null,error=null;
    try {
      const e=get(command.id),element=main(e),input=control(e);
      // Inert presentation subtrees can still be measured (for example an
      // animated duplicate). Detached ranges have no physical host box.
      if(!e.start.isConnected) throw Error("disconnected range");
      switch(command.kind) {
        case "rich_selection": value=rich.snapshot(e);break;
        case "file_read": case "file_preview": case "file_preview_url": value=await files.query(e,command);break;
        case "bounds": {const r=element.getBoundingClientRect();value={x:r.x,y:r.y,width:r.width,height:r.height};break;}
        case "scroll": value={x:element.scrollLeft,y:element.scrollTop};break;
        case "scroll_metrics": value={x:element.scrollLeft,y:element.scrollTop,...viewport(element),content_width:element.scrollWidth,content_height:element.scrollHeight};break;
        case "focus": value=document.activeElement===input;break;
        case "selection":
          if(typeof input.selectionStart!=="number") throw Error("selection unavailable");
          value={start:input.selectionStart,end:input.selectionEnd};break;
        default: throw Error("unknown query");
      }
    } catch(reason) {error=String(reason);}
    post({type:"response",token:command.token,value,error});
  }
  let clipboardPending=0;
  async function copyText(e,a) {
    const complete=outcome=>{if(entries.get(e.id)===e)event(e,{kind:'clipboard',request:a.request,revision:a.revision,outcome});};
    if(!config.textClipboard||!alive(e)||control(e).disabled||e.clipboardRevision!==a.revision){complete('unavailable');return;}
    if(clipboardPending>=16||exceedsBytes(a.text, 65536)){complete('failed');return;}
    clipboardPending++;
    try {
      // A temporary plain-text editor avoids HTML interpretation. Restore the
      // exact original input selection, including UTF-16 surrogate boundaries.
      const active=document.activeElement;const selection=active&&typeof active.selectionStart==='number'?{start:active.selectionStart,end:active.selectionEnd,direction:active.selectionDirection}:null;
      const selected=window.getSelection();const ranges=selected?[...Array(selected.rangeCount)].map((_,i)=>selected.getRangeAt(i).cloneRange()):[];
      const editor=document.createElement('textarea');editor.value=a.text;editor.readOnly=true;editor.style.cssText='position:fixed;left:-10000px;top:0';document.body.appendChild(editor);
      let written=false;
      try {editor.select();written=document.execCommand('copy');}catch(_){}finally{editor.value='';editor.remove();if(active?.isConnected){active.focus({preventScroll:true});if(selection)active.setSelectionRange(selection.start,selection.end,selection.direction);}if(!selection&&selected){selected.removeAllRanges();for(const range of ranges)if(range.commonAncestorContainer.isConnected)selected.addRange(range);}}
      if(written){complete('written');return;}
      if(!alive(e)||e.clipboardRevision!==a.revision){complete('failed');return;}
      if(!navigator.clipboard?.writeText){complete('unavailable');return;}
      try{await navigator.clipboard.writeText(a.text);complete('written');}catch(error){complete(error?.name==='NotAllowedError'?'denied':'failed');}
    }finally{clipboardPending--;}
  }
  function action(command) {
    const e=get(command.id),element=main(e),input=control(e),a=command.action;
    if(files.action(e,a)) return;
    if(a.kind==='copy_text'){copyText(e,a).catch(fault);return;}
    if(a.kind==="exit_menu") {
      if(element?.isConnected && !element.closest("[inert]")) layers.exitMenu(element,a.backwards);
      return;
    }
    if(!alive(e)) return;
    switch(a.kind) {
      case "rich_selection": if(!e.composing && e.revision===a.revision) rich.select(e,a.selection);break;
      case "focus": input.focus({preventScroll:true});break;
      case "scroll":
        element.scrollTo({left:a.x,top:a.y,behavior:"instant"});
        e.ack={requested_x:a.x,requested_y:a.y,x:element.scrollLeft,y:element.scrollTop};scroll(e);break;
      case "raise_layer": layers.raise(element);break;
      case "reveal_option": keyboard.revealOption(element);break;
      case "reveal": element.scrollIntoView({block:"nearest",inline:"nearest",behavior:"instant"});break;
      case "selection":
        if(e.revision===a.revision && !e.composing) input.setSelectionRange(a.start,a.end,a.direction);
        break;
      default: throw Error("unknown action");
    }
  }
  const media=matchMedia("(prefers-color-scheme:dark)");
  const color = () => { for(const e of entries.values()) if(e.interests.has("ColorSchemeChanged") && alive(e)) event(e,{kind:"color_scheme",dark:media.matches}); };
  media.addEventListener("change",color);
  function apply(command) {
    if(command.op==="file_result") return files.accept(command.batch,command.accepted);
    if(command.op==="input_done") return inputDone(command);
    if(command.op==="create") return create(command);
    if(command.op==="create_plan") return createPlan(command);
    if(command.op==="query") return query(command);
    if(command.op==="action") return action(command);
    if(command.op==="place") return place(command);
    if(command.op==="css") { document.getElementById("glory-author").textContent=command.value; return; }
    const e=get(command.id);
    switch(command.op) {
      case "clipboard_source": e.clipboardRevision=command.revision;break;
      case "local_media": {
        stopMedia(e);
        e.mediaConfig=command.value;e.mediaPosition=0;e.mediaSuspended=false;
        if(command.value) mediaEntries.add(e); else mediaEntries.delete(e);
        if(alive(e)) installMedia(e);else e.mediaSuspended=!!command.value;
        break;
      }
      case "display": {
        if (!e.display) throw Error("display target");
        for (const [slot, value] of command.values) {
          const def = e.display.definition.slots[slot], target = e.display.targets[slot];
          if (!def || !target) throw Error("display slot");
          if (def[1] === 0) target.nodeValue = value;
          else if (def[1] === 1) target.setAttribute(def[2], value);
          else if (def[1] === 5) target.classList.toggle(def[2], Boolean(value));
          else throw Error("display patch kind");
        }
        break;
      }
      case "patch":
        for(const edit of command.edits) switch(edit.kind) {
          case "revision": if(e.parts.has("picker") && e.revision!==edit.value) files.clear(e); e.requested=edit.value; if(e.edit!=="Text" && !(e.edit==="Rich" && e.composing)) e.revision=edit.value;break;
          case "attribute": attribute(e,edit.part,edit.name,edit.value);break;
          case "property": property(e,edit.part,edit.name,edit.value);break;
          case "text": {
            const target=e.parts.get(edit.part);
            if(target.nodeType!==Node.TEXT_NODE) throw Error("text patch cannot replace children");
            target.data=edit.value;break;
          }
          default: throw Error("unknown edit");
        }
        break;
      case "listen": {
        if(command.enabled) e.interests.add(command.kind); else {
          e.interests.delete(command.kind);
          if(command.kind==="Pointer" || command.kind==="PointerWithin")
            cancelPointerMove(p => !(observed(p,"PointerWithin") || observed(p,"Pointer")));
        }
        const element=main(e);
        if(command.kind==="Resize") { if(command.enabled) {observer.observe(element,{box:"border-box"});resize(e);} else observer.unobserve(element); }
        if(command.kind==="Scroll" && command.enabled) scroll(e);
        if(command.kind==="ColorSchemeChanged" && command.enabled && alive(e)) event(e,{kind:"color_scheme",dark:media.matches});
        break;
      }
      case "suspend": suspend(e);break;
      case "layer_position": layers.position(command); break;
      case "dispose":
        extract(e);
        for(const id of command.subtree) {
          const old=entries.get(id);
          if(old) { if(pendingPointerMove===old) cancelPointerMove(); layers.track(main(old),false); files.clear(old); if(drag?.e===old)finishDrag("cancel",drag.x,drag.y); stopMedia(old); if(main(old)) observer.unobserve(main(old)); if(old.display && --old.display.definition.references===0) declarations.delete(old.display.declaration); entries.delete(id); mediaEntries.delete(old); editing.delete(old); old.proposal=null; old.dirty=false; old.park.replaceChildren(); }
        }
        break;
      default: throw Error("unknown operation");
    }
  }
  let dispatchedSequence = 0n, pendingBatches = 0, batchChain = Promise.resolve();
  function applyBatch(batch) {
    if(stopped) return;
    try {
      if(batch.v!==config.v || batch.session!==config.session || BigInt(batch.sequence)!==sequence+1n) throw Error("batch identity/order");
      sequence=BigInt(batch.sequence);
      // Queries and actions observe preceding edits, including newly opened popovers.
      // Keep command order across interleaved edits without syncing per query.
      let dirty=false, acted=false;
      const sync = () => {
        plots.refresh();
        layers.sync(root);
        dirty=acted=false;
      };
      for(const command of batch.commands) {
        if(command.op==="action" || command.op==="query") {
          if(dirty) sync();
          if(command.op==="action") acted=true;
        } else dirty=true;
        apply(command);
      }
      // Actions such as scroll can move plot bounds and layer anchors.
      if(dirty || acted) sync();
      flushActions();
      post({type:"ack",sequence:batch.sequence});
    } catch(error) {fault(error);}
  }
  Object.defineProperty(window,"__gloryWryReceive",{value:batch=>{
    if(stopped) return;
    let seq;
    try {
      if(!batch || batch.v!==config.v || batch.session!==config.session) throw Error("batch identity/order");
      seq=BigInt(batch.sequence);
      if(seq!==dispatchedSequence+1n || pendingBatches>=(config.maxPipelineBatches||8)) throw Error("batch identity/order");
    } catch(error) {fault(error);return;}
    dispatchedSequence=seq;
    if(pendingBatches===0) { applyBatch(batch); return; }
    pendingBatches+=1;
    batchChain=batchChain.then(()=>{pendingBatches-=1;applyBatch(batch);}).catch(fault);
  }});
  Object.defineProperty(window,"__gloryWryPull",{value:(session,seqStr)=> {
    if(stopped) return;
    let seq;
    try {
      seq=BigInt(seqStr);
      if(session!==config.session || seq!==dispatchedSequence+1n || pendingBatches>=(config.maxPipelineBatches||8)) throw Error("batch pull identity/order");
    } catch(error) {fault(error);return;}
    dispatchedSequence=seq;
    pendingBatches+=1;
    const fetched=fetch(`/__glory/batch?session=${encodeURIComponent(session)}&seq=${encodeURIComponent(seqStr)}`,{cache:"no-store"})
      .then(response=>{if(!response.ok) throw Error("batch pull HTTP "+response.status); return response.json();})
      .then(batch=>({batch}),error=>({error}));
    batchChain=batchChain.then(()=>fetched).then(result=>{
      pendingBatches-=1;
      if(stopped) return;
      if(result.error) fault(result.error); else applyBatch(result.batch);
    });
  }});
  // Pointer capture is host-owned. Only finite semantic observations leave the
  // interpreter; applications decide what a completed drag means.
  let drag=null, suppressClick=false;
  const dragBlocked=e=>!alive(e) || main(e)?.closest("[hidden],[inert],[data-gly-hidden],[aria-disabled=true],[aria-readonly=true]");
  function dragObserver(target) {
    let entry = origin(target);
    while (entry && !entry.interests.has("Drag")) {
      entry = entry.parent ? entries.get(entry.parent) : null;
    }
    return entry;
  }

  const thresholdCapture = capture => capture === "threshold" || capture === "threshold-preview";

  function hitDragTarget(x, y) {
    let entry = origin(document.elementFromPoint(x, y));
    while (entry) {
      const capture = main(entry)?.getAttribute("data-gly-drag-capture");
      if (entry.interests.has("Drag") && !dragBlocked(entry)
          && (!capture || thresholdCapture(capture))) return entry;
      entry = entry.parent ? entries.get(entry.parent) : null;
    }
    return null;
  }

  function createDragPreview(source) {
    const label = source.getAttribute("aria-label");
    if (!label) return null;
    const preview = document.createElement("div");
    preview.setAttribute("data-gly-drag-preview", "");
    preview.setAttribute("aria-hidden", "true");
    preview.textContent = label;
    preview.style.visibility = "hidden";
    const style = getComputedStyle(source);
    for (const property of ["font", "color-scheme", "--gly-drag-preview-bg",
                             "--gly-drag-preview-text", "--gly-drag-preview-line"]) {
      const value = style.getPropertyValue(property);
      if (value) preview.style.setProperty(property, value);
    }
    document.body.appendChild(preview);
    return preview;
  }

  function placeDragPreview(session) {
    const preview = session.preview;
    if (!preview) return;
    const x = Math.max(8, Math.min(session.x + 14, innerWidth - preview.offsetWidth - 8));
    const y = Math.max(8, Math.min(session.y + 16, innerHeight - preview.offsetHeight - 8));
    const position = "translate(" + x + "px," + y + "px)";
    if (session.previewPosition !== position) {
      preview.style.transform = position;
      preview.style.removeProperty("visibility");
      session.previewPosition = position;
    }
  }

  function flushDragMove() {
    if (!drag) return;
    if (drag.moveFrame) {
      cancelAnimationFrame(drag.moveFrame);
      drag.moveFrame = 0;
    }
    if (!drag.started || !drag.movePending) return;
    if (dragBlocked(drag.e)) {
      finishDrag("cancel", drag.x, drag.y);
      return;
    }
    drag.movePending = false;
    if (entries.get(drag.e.id) === drag.e) {
      event(drag.e, {kind:"drag",phase:"move",x:drag.x,y:drag.y});
    }
  }
  function finishDrag(phase,x,y) {
    const previous=drag;drag=null;
    if (previous?.moveFrame) {
      cancelAnimationFrame(previous.moveFrame);
      previous.moveFrame = 0;
    }
    if (!previous?.started) return;
    previous.preview?.remove();
    if (entries.get(previous.e.id) === previous.e) {
      if (phase === "drop" && previous.movePending && !dragBlocked(previous.e)) {
        previous.movePending = false;
        event(previous.e, {kind:"drag",phase:"move",x:previous.x,y:previous.y});
      }
      const targeted = phase === "drop" && previous.threshold;
      const target = targeted ? hitDragTarget(x, y) : previous.e;
      if (!target) event(previous.e, {kind:"drag",phase:"cancel",x,y});
      else if (targeted) event(target, {kind:"drag",phase,x,y,from:previous.e.id});
      else event(target, {kind:"drag",phase,x,y});
    }
    try{previous.element.releasePointerCapture(previous.pointer);}catch(_){}
  }
  function dragScroll(session) {
    if (drag !== session || !session.started) return;
    if(dragBlocked(drag.e)){finishDrag("cancel",drag.x,drag.y);return;}
    placeDragPreview(drag);
    let changed=false, vertical=false, horizontal=false;
    for(let element=document.elementFromPoint(drag.x,drag.y);element && element!==root;element=element.parentElement) {
      const rect=element.getBoundingClientRect(),style=getComputedStyle(element);
      const delta=(point,start,end)=>point<start+28?-10:point>end-28?10:0;
      if(!vertical && /(auto|scroll)/.test(style.overflowY) && element.scrollHeight>element.clientHeight) {
        const old=element.scrollTop;element.scrollTop+=delta(drag.y,rect.top,rect.bottom);
        vertical=element.scrollTop!==old;changed||=vertical;
      }
      if(!horizontal && /(auto|scroll)/.test(style.overflowX) && element.scrollWidth>element.clientWidth) {
        const old=element.scrollLeft;element.scrollLeft+=delta(drag.x,rect.left,rect.right);
        horizontal=element.scrollLeft!==old;changed||=horizontal;
      }
    }
    if(changed){drag.movePending=false;event(drag.e,{kind:"drag",phase:"move",x:drag.x,y:drag.y});}
    requestAnimationFrame(() => dragScroll(session));
  }
  function startDrag(raw, session) {
    try { session.element.setPointerCapture(raw.pointerId); }
    catch (_) { drag = null; return false; }
    session.started = true;
    if (session.showPreview) session.preview = createDragPreview(session.element);
    raw.preventDefault();
    if (session.focus) session.element.focus({preventScroll:true});
    event(session.e,{kind:"drag",phase:"start",x:session.x,y:session.y});
    requestAnimationFrame(() => dragScroll(session));
    return true;
  }

  function receiveDrag(raw) {
    if (raw.type === "pointerdown") {
      flushDragMove();
      flushPointerMove();
      plots.flush();
      if (raw.button !== 0 || !raw.isPrimary || keyboard.pointer(raw)) return;
      // WebKit on macOS does not focus buttons on a mouse press. Give enabled
      // tab stops actual focus before the editor loses it, so focus-within forms
      // can distinguish Cancel/Add from an outside click. Programmatic-only
      // controls retain their explicit non-pointer focus policy.
      const button=raw.target.closest?.("button");
      const owner=button && (origin(button) || displayOrigin(button));
      if(!raw.defaultPrevented && owner && alive(owner)
          && !button.disabled && button.tabIndex>=0 && button.getAttribute("aria-disabled")!=="true") {
        // Cancel WebKit's subsequent default mouse focus clearing. Click still
        // activates on release; no activation is sent from this press handler.
        // A canceled press also suppresses native dragstart on draggable rows
        // containing buttons. Leave the drag gesture to the WebView there.
        if (!button.closest('[draggable="true" i]')) raw.preventDefault();
        button.focus({preventScroll:true});
      }
      suppressClick = false;
      if (drag) finishDrag("cancel",drag.x,drag.y);
      const entry = dragObserver(raw.target);
      if (!entry || dragBlocked(entry)) return;
      const element = main(entry), capture = element.getAttribute("data-gly-drag-capture");
      const range = element.matches("[data-gly-slider],[data-gly-splitter]");
      if ((!capture && !range) || raw.target.closest?.("input,textarea,select,[contenteditable=true]")) return;
      const threshold = thresholdCapture(capture);
      if (!threshold && raw.target.closest?.("button,a")) return;
      drag = {e:entry,element,pointer:raw.pointerId,x:raw.clientX,y:raw.clientY,
              threshold,focus:range || capture==="press-focus",showPreview:capture==="threshold-preview",
              started:false,moveFrame:0,movePending:false};
      if (!threshold) startDrag(raw,drag);
      return;
    }
    if (!drag || raw.pointerId !== drag.pointer) return;
    const x = raw.clientX, y = raw.clientY;
    if (dragBlocked(drag.e) || raw.type === "pointercancel" || raw.type === "lostpointercapture") {
      finishDrag("cancel",x,y);
      return;
    }
    if (raw.type === "pointermove") {
      if (!drag.started && (Math.hypot(x-drag.x,y-drag.y) < 6 || !startDrag(raw,drag))) return;
      raw.preventDefault();
      drag.x=x; drag.y=y; drag.movePending=true;
      placeDragPreview(drag);
      if (!drag.moveFrame) {
        const session = drag;
        session.moveFrame = requestAnimationFrame(() => {
          session.moveFrame = 0;
          if (drag === session && session.started && session.movePending) {
            if (dragBlocked(session.e)) { finishDrag("cancel", session.x, session.y); return; }
            session.movePending = false;
            event(session.e,{kind:"drag",phase:"move",x:session.x,y:session.y});
          }
        });
      }
    } else if (raw.type === "pointerup") {
      if (drag.started) {
        raw.preventDefault();
        suppressClick = true;
      }
      finishDrag("drop",x,y);
    }
  }
  window.addEventListener("blur",()=>{if(drag)finishDrag("cancel",drag.x,drag.y);});
  window.addEventListener("keydown",raw=>{if(raw.key==="Escape" && drag){if(drag.started)raw.preventDefault();finishDrag("cancel",drag.x,drag.y);}},true);
  const keyboard = createKeyboard({bindings:config.keyBindings,event,origin,observed,control,readValue,canonical});
  const plots = createPlots({origin, parent:e => entries.get(e.parent), main, alive, event});
  const layers = createLayers({origin, event, post, createMotion, revealOption:keyboard.revealOption});
  function receiveContext(raw, keyboard) {
    const target = raw.target.closest?.("[data-gly-context]");
    const entry = origin(target);
    if (!entry?.interests.has("ContextMenu") || dragBlocked(entry)) return false;
    if (target.dataset.glyContext === "native-editors" &&
        raw.target.closest?.("input,textarea,select,[contenteditable=true]")) return false;
    const rect = keyboard ? target.getBoundingClientRect() : null;
    raw.preventDefault();
    raw.stopImmediatePropagation();
    layers.dismissOtherContext(target);
    event(entry,{kind:"context_menu",keyboard,x:rect ? rect.left : raw.clientX,y:rect ? rect.bottom : raw.clientY});
    return true;
  }

  let pointerFrame = 0, pendingPointerMove = null;
  function cancelPointerMove(predicate) {
    if (pendingPointerMove && (!predicate || predicate(pendingPointerMove))) {
      pendingPointerMove = null;
      if (pointerFrame) {
        cancelAnimationFrame(pointerFrame);
        pointerFrame = 0;
      }
    }
  }
  function flushPointerMove() {
    if (pointerFrame) {
      cancelAnimationFrame(pointerFrame);
      pointerFrame = 0;
    }
    const entry = pendingPointerMove;
    pendingPointerMove = null;
    if (entry && entries.get(entry.id) === entry && alive(entry) &&
        (observed(entry, "PointerWithin") || observed(entry, "Pointer"))) {
      event(entry, {kind:"pointer", phase:"move", related:null});
    }
  }
  function receivePointer(raw) {
    if (raw.pointerType !== "mouse" && raw.pointerType !== "pen") return;
    if (raw.type !== "pointermove") flushPointerMove();
    const entry = origin(raw.target);
    if (!entry || !alive(entry) || !(observed(entry, "PointerWithin") || observed(entry, "Pointer"))) return;
    if (raw.type === "pointermove") {
      if (pendingPointerMove && pendingPointerMove !== entry) flushPointerMove();
      pendingPointerMove = entry;
      if (!pointerFrame) {
        pointerFrame = requestAnimationFrame(() => {
          pointerFrame = 0;
          flushPointerMove();
        });
      }
      return;
    }
    const phase = {pointerover:"enter", pointerout:"leave"}[raw.type];
    const related = origin(raw.relatedTarget);
    if (related !== entry) event(entry, {kind:"pointer", phase, related:related?.id});
  }
  function receive(domEvent) {
    if (domEvent.type !== "scroll") {
      flushDragMove();
      flushPointerMove();
      plots.flush();
    }
    const e=origin(domEvent.target);
    if (domEvent.type === "click" && !suppressClick) {
      const rawEl = domEvent.target instanceof Element ? domEvent.target : domEvent.target?.parentElement;
      const modified = domEvent.button !== 0 || domEvent.ctrlKey || domEvent.metaKey || domEvent.shiftKey || domEvent.altKey;
      let outermost = null;
      if (rawEl && root.contains(rawEl)) for (let cur = rawEl; cur && cur !== root; cur = cur.parentElement) {
        if (!cur.hasAttribute("data-gly-dclick")) continue;
        const displayOwner = displayOwners.get(cur), slot = Number(cur.getAttribute("data-gly-dclick"));
        if (displayOwner?.display && Number.isInteger(slot) && displayOwner.display.targets[slot] === cur &&
            alive(displayOwner) && !cur.closest("[inert],[data-gly-hidden],[aria-disabled=true]")) {
          outermost = cur;
          if (cur.localName === "a" && cur.hasAttribute("href")) {
            if (modified) continue;
            domEvent.preventDefault();
          }
          if (!cur.hasAttribute("disabled") && displayOwner.interests.has("DisplayClick"))
            event(displayOwner, { kind: "display_click", slot });
        }
      }
      if (outermost && (!e || !outermost.contains(main(e)))) return;
    }
    if(!e || !alive(e)) return;
    if(rich.receive(e,domEvent)) return;
    const input=control(e), element=main(e);
    const disabled=!input || input.disabled || element.getAttribute("aria-disabled")==="true";
    switch(domEvent.type) {
      case "paste": keyboard.paste(domEvent,e);break;
      case "submit": case "reset": {
        if(!element.matches("form[data-gly-form]")) return;
        domEvent.preventDefault();
        if(domEvent.type==="reset") {
          if(e.interests.has("Reset")) event(e,{kind:"form_reset"});
        } else if(e.interests.has("Submit")) {
          const submitter=origin(domEvent.submitter);
          if(!domEvent.submitter || submitter) event(e,{kind:"form_submit",submitter:submitter?.id ?? null});
        }
        return;
      }
      case "contextmenu": receiveContext(domEvent,false);break;
      case "click": {
        if(suppressClick){suppressClick=false;domEvent.preventDefault();domEvent.stopPropagation();return;}
        if(disabled || input.readOnly && e.edit==="Check") {domEvent.preventDefault();return;}
        if(e.edit==="Check" && domEvent.target!==input && keyboard.menuSearchPointer(domEvent.target)) {
          domEvent.preventDefault();input.click();return;
        }
        const formAction=domEvent.target.closest?.("[data-gly-form-action]");
        if(formAction) {
          domEvent.preventDefault();
          const action=origin(formAction);
          if(action && !formAction.matches(":disabled") && !formAction.closest("[aria-disabled=true]")) event(action,{kind:"activate"});
          return;
        }
        if(e.prevent || element.tagName==="A") domEvent.preventDefault();
        if(observed(e,"Activate")) event(e,{kind:"activate"});break;
      }
      case "beforeinput":
        if(e.edit==="Text" && input.tagName==="TEXTAREA" && !disabled && !input.readOnly && !e.composing && e.interests.has("RichCommand") && ["historyUndo","historyRedo"].includes(domEvent.inputType)) {
          domEvent.preventDefault();event(e,{kind:"rich_command",command:domEvent.inputType==="historyUndo"?"undo":"redo",revision:e.revision,selection:{start:input.selectionStart,end:input.selectionEnd,direction:input.selectionDirection}});return;
        }
        if(e.edit==="Text" && !disabled && !input.readOnly && e.interests.has("InputEdit")) {
          const selection=textSelection(input,Number(element.dataset.glyInputEdit));
          const type=domEvent.inputType || "";
          const intent=type==="deleteContentBackward" ? "delete_backward" :
            type==="deleteContentForward" ? "delete_forward" : type.startsWith("insert") ? "insert" : "replace";
          e.beforeEdit=selection ? {revision:e.revision,selection,intent} : null;
        }
        break;
      case "input":
        if(e.edit!=="Text" || disabled || input.readOnly) return;
        if(!e.composing && domEvent.isComposing) event(e,{kind:"composition",active:true});
        e.composing ||= !!domEvent.isComposing;
        sendTextEdit(e);break;
      case "change":
        if (e.edit==="Select" && !disabled && e.interests.has("SelectChanged")) {
          const keys = Array.from(input.selectedOptions)
            .filter(option => option.hasAttribute("data-gly-option")).map(option => option.dataset.glyOption);
          event(e,{kind:"select",keys,revision:e.revision});
        }
        if(e.edit==="Check" && !disabled && !input.readOnly && e.interests.has("CheckedChanged")) event(e,{kind:"checked",value:input.checked});break;
      case "compositionstart":
        if(e.edit!=="Text") return;
        e.composing=true;
        event(e,{kind:"composition",active:true});break;
      case "compositionend":
        if(e.edit!=="Text") return;
        e.composing=false;
        if(e.pending!==null) property(e,e.control,"value",e.pending);
        event(e,{kind:"composition",active:false});
        sendTextEdit(e);break;
      case "focusin": case "focusout":
        if(observed(e,"FocusWithin") || e.interests.has("FocusChanged")) event(e,{kind:"focus",focused:domEvent.type==="focusin"});break;
      case "scroll": if(domEvent.target===element) scroll(e);break;
      case "keydown": {
        if(keyboard.key(domEvent,e) || domEvent.defaultPrevented || domEvent.isComposing || e.composing || domEvent.altKey) return;
        const key=domEvent.key,editable=e.edit==="Text";
        const chord=domEvent.ctrlKey || domEvent.metaKey;
        if(editable && element.tagName==="TEXTAREA" && !element.readOnly && !element.disabled && e.interests.has("RichCommand") && !domEvent.repeat) {
          const lower=key.toLowerCase();
          const command=chord ? ({z:domEvent.shiftKey?"redo":"undo",y:"redo",b:!domEvent.shiftKey&&"bold",i:!domEvent.shiftKey&&"italic","`":"code","]":"indent","[":"outdent"})[lower] : key==="Enter"&&!domEvent.shiftKey?"continue_line":null;
          if(command && typeof element.selectionStart==="number") {
            domEvent.preventDefault();event(e,{kind:"rich_command",command,revision:e.revision,selection:{start:element.selectionStart,end:element.selectionEnd,direction:element.selectionDirection}});return;
          }
        }
        const boundary=domEvent.target.closest?.("[data-gly-navigation]");
        const virtual=element.closest("[data-gly-virtual=root]");
        if(!boundary && !editable && e.edit!=="Select" && !domEvent.ctrlKey && !domEvent.metaKey && !domEvent.shiftKey &&
            (!virtual ? observed(e,"Navigate") : domEvent.target===element && document.activeElement===element &&
              element.matches("[data-gly-virtual=root],[data-gly-virtual=row]") && origin(virtual)?.interests.has("Navigate"))) {
          const command={ArrowUp:"previous",ArrowDown:"next",Home:"first",End:"last",PageUp:"page_previous",PageDown:"page_next"}[key];
          if(command) {domEvent.preventDefault();event(e,{kind:"navigate",command});return;}
        }
        if(domEvent.repeat) return;
        if (!chord && ((key==="F10" && domEvent.shiftKey) || (key==="ContextMenu" && !domEvent.shiftKey)) &&
            receiveContext(domEvent,true)) return;
        if(key==="Enter" && editable && input.tagName!=="TEXTAREA" && !disabled && !input.readOnly && e.interests.has("Commit")) {
          domEvent.preventDefault();event(e,{kind:"commit",value:readValue(e),revision:e.revision});
        }
        const command=key==="Escape"?"dismiss":editable?(key==="Enter"&&!domEvent.shiftKey?"submit":null):
          chord&&!domEvent.shiftKey&&key.toLowerCase()==="k"?"palette":chord&&!domEvent.shiftKey&&key.toLowerCase()==="f"?"search":
          key==="?"||chord&&key==="/"||domEvent.shiftKey&&key==="/"?"help":null;
        if(command==="palette" && observed(e,"Palette")) {domEvent.preventDefault();event(e,{kind:"palette"});return;}
        const implicitSubmit=command==="submit" && !chord && !domEvent.shiftKey && editable && input.tagName!=="TEXTAREA" && element.closest("form[data-gly-form]");
        if(command && (implicitSubmit || observed(e,"Keyboard"))) {domEvent.preventDefault();event(e,{kind:"keyboard",command});}
        break;
      }
    }
  }
  function start() {
    root=document.getElementById("glory-root");
    if(!root) {fault("missing Glory mount");return;}
    for(const name of ["submit","reset","contextmenu","drop","click","paste","beforeinput","input","change","compositionstart","compositionend","focusin","focusout","scroll","keydown"])
      root.addEventListener(name,receive,true);
    for(const name of ["pointerdown","pointermove","pointerup","pointercancel","lostpointercapture"])root.addEventListener(name,receiveDrag,true);
    for (const name of ["pointerover","pointerout","pointermove"])
      root.addEventListener(name,receivePointer,true);
    if(config.files) for(const name of ["dragover","drop"]) root.addEventListener(name,files.drop,true);
    post({type:"ready"});
  }
  if(document.readyState==="loading") document.addEventListener("DOMContentLoaded",start,{once:true}); else start();
}
