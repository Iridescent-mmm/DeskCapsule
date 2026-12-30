"""Run after npm run build with Python Playwright and Edge. Intercepts every request locally."""
from playwright.sync_api import sync_playwright
from pathlib import Path
from urllib.parse import urlparse
import mimetypes,os
root=Path("dist").resolve()
with sync_playwright() as pw:
 browser=pw.chromium.launch(channel="msedge",headless=True)
 page=browser.new_page(viewport={"width":332,"height":340})
 page.set_default_timeout(6000)
 errors=[]
 page.on("pageerror",lambda e:errors.append(str(e)))
 def serve(route):
    url=urlparse(route.request.url)
    f=(root/(url.path.strip("/") or "index.html")).resolve()
    if url.hostname=="dc.test" and f.is_relative_to(root) and f.is_file():
        route.fulfill(path=f,content_type="application/javascript" if f.suffix==".js" else mimetypes.guess_type(f.name)[0])
    else:route.abort()
 page.route("**/*",serve)
 page.add_init_script("""window.ev={};window.calls=[];window.fail=false;
 // Intercept before the app registers listeners. Chromium still releases capture.
 window.addEventListener("pointerup",e=>{if(window.dropUp)e.stopImmediatePropagation()},true);
 window.addEventListener("lostpointercapture",()=>window.captureLost=true,true);
 window.addEventListener("pointerdown",e=>window.lastPointer=e.pointerId,true);
 let multiApps=Array.from({length:7},(_,k)=>({id:"m"+k,name:"App"+k,path:"C:\\\\vault\\\\App"+k+".lnk",color:"#2563eb",glyph:"globe",isSystem:false,vaulted:true,slot:k}));
 let cfg={folders:Array.from({length:10},(_,i)=>({id:"id"+i,title:"Box"+i,col:i%3,row:Math.floor(i/3),apps:i===0?[{id:"a1",name:"QQ",path:"C:\\\\vault\\\\QQ.lnk",color:"#2563eb",glyph:"globe",isSystem:false,vaulted:true,slot:0}]:(i===1?multiApps:[])})),desktopApps:[],alpha:0.5,blur:40,stiffness:520,damping:40,engine:'spring',timeScale:1,radius:38,podGridMode:"2x2",hideNativeIcons:false,autoSuspend:true,autostart:true,closeOnLaunch:true,showGridLines:false};
 window.__TAURI_INTERNALS__={transformCallback:f=>f,invoke:async(name,args)=>{
 calls.push({name,args});
 if(name==="sync_hit_regions"){
   if(!args.fullWindow && window.rejectPass){
     window.rejectPass=false;window.failedPass=true;throw Error("temporary region failure");
   }
   window.applied=args;
 }
 if(name==="absorb_dropped_paths")return new Promise(resolve=>window.releaseMove=()=>resolve([]));
 if(name==="get_initial_payload")return {config:cfg,scannedItems:[],wallpaper:{isDark:false},workArea:{width:332,height:340},gridMetrics:{originX:20,originY:16,cellW:104,cellH:108,podSize:56,iconTop:8,shortcutSize:56,autoArrange:false,occupiedCells:[]}};
 if(name==="fetch_desktop_grid_metrics")return {originX:20,originY:16,cellW:104,cellH:108,podSize:56,iconTop:8,shortcutSize:56,autoArrange:false,occupiedCells:[]};
 if(name==="query_shell_commands")return [{clsid:"B41DB860-64E4-11D2-9906-E49FADC173CA",title:"WinRAR",iconUrl:null,disabled:false,hasSubcommands:true,subcommands:[{index:0,title:"添加到压缩文件...",iconUrl:null,disabled:false},{index:1,title:"添加到 QQ.rar",iconUrl:null,disabled:false}]}];
 if(name==="rename_capsule_item")return {oldPath:args.path,newPath:"C:\\\\vault\\\\"+args.newName+".lnk",newName:args.newName,newOriginalDesktopPath:null,newIconDataUrl:null};
 if(name==="recycle_capsule_item")return {removedIds:["a1"],removedPaths:[args.path]};
 if(name==="toggle_native_icons"||name==="toggle_auto_suspend"||name==="toggle_autostart")return null;
 if(name==="plugin:event|listen"){ev[args.event]=args.handler;return 1}
 if(name==="save_layout_config"){if(fail)throw Error("disk busy");cfg=args.config;window.saved=cfg}
 if(name==="finish_exit")return {...cfg,folders:[{...cfg.folders[0],title:"Updated"}]};
 }}""")
 page.goto("http://dc.test/")
 page.wait_for_function("!!ev['prepare-exit'] && document.querySelectorAll('.folder-pod').length===9")
 page.wait_for_function("calls.some(c=>c.name==='notify_frontend_ready')")
 print("grid",page.locator('.folder-pod').count())

 # 1. 1-frame fast open + immediate Escape must never leave panel stuck open
 page.locator(".folder-pod").first.click()
 page.keyboard.press("Escape")
 page.wait_for_timeout(260)
 assert page.locator(".morph-folder-panel.is-mounted").count()==0, "1-frame open+Escape stuck panel open"
 print("fast open+escape ok")

 # 2. Narrow 3x2 grid (<=720px) + 7 items => 2 pages, --panel-cols=3, ArrowRight pagination
 page.locator(".folder-pod").nth(1).click()
 page.locator(".app-tile").first.wait_for()
 page.wait_for_timeout(380)
 cols_var=page.locator(".folder-page").first.evaluate("el => getComputedStyle(el).getPropertyValue('--panel-cols').trim()")
 assert cols_var=="3", f"expected --panel-cols=3 in narrow viewport, got {cols_var!r}"
 assert page.locator(".page-dot").count()==2, "expected 2 pages for 7 items in 3x2 narrow viewport"
 page.keyboard.press("ArrowRight")
 page.wait_for_function("document.querySelectorAll('.page-dot')[1]?.classList.contains('is-active')")
 page.keyboard.press("Escape")
 page.wait_for_timeout(260)
 print("narrow 3x2 pagination ok")

 # 3. Verify Windows 11 modern context menu, cascading submenu, clipboard copy, keyboard Enter on focused button, rename, blur dismiss
 page.locator(".folder-pod").first.click()
 page.locator(".app-tile").first.wait_for()
 page.wait_for_timeout(380)
 page.locator(".app-tile").first.click(button="right")
 page.locator(".win11-ctx-menu").first.wait_for()
 page.locator(".win11-ctx-row:has-text('WinRAR')").first.wait_for()
 page.locator(".win11-ctx-row",has_text="WinRAR").hover()
 page.locator(".win11-ctx-submenu").first.wait_for()
 page.locator(".win11-ctx-submenu .win11-ctx-row").nth(1).click()
 page.wait_for_function("calls.some(c=>c.name==='invoke_shell_command' && c.args.subIndex===1)")

 # Verify Enter on a focused menu row triggers THAT row (not hijacked to '打开')
 page.evaluate("calls.length=0")
 page.locator(".app-tile").first.click(button="right")
 page.locator(".win11-ctx-menu").first.wait_for()
 copy_btn=page.locator(".win11-tool-btn",has_text="复制")
 copy_btn.focus()
 page.keyboard.press("Enter")
 page.wait_for_function("calls.some(c=>c.name==='clipboard_copy_or_cut_item' && c.args.isCut===false)")
 assert not page.evaluate("calls.some(c=>c.name==='launch_item')"), "Enter on focused tool btn hijacked to launch!"

 page.locator(".app-tile").first.click(button="right")
 page.locator(".win11-ctx-menu").first.wait_for()
 page.locator(".win11-tool-btn",has_text="重命名").click()
 page.locator(".modal-input").first.wait_for()
 page.locator(".modal-input").fill("QQ音乐")
 page.locator(".modal-input").press("Enter")
 page.wait_for_function("document.querySelector('.app-tile-name')?.innerText==='QQ音乐'")
 page.locator(".app-tile").first.click(button="right")
 page.locator(".win11-ctx-menu").first.wait_for()
 page.evaluate("window.dispatchEvent(new Event('blur'))")
 page.wait_for_function("!document.querySelector('.win11-ctx-menu')")
 page.locator(".folder-backdrop-scrim").dispatch_event("pointerdown")
 page.wait_for_timeout(320)
 print("win11 ctx menu & focus-Enter ok")

 # 4. Escape during active grid drag cancels drag without persisting layout mutation
 page.evaluate("window.saved=null")
 pod_box=page.locator(".folder-pod").nth(2).bounding_box()
 page.mouse.move(pod_box["x"]+20, pod_box["y"]+20)
 page.mouse.down()
 page.mouse.move(pod_box["x"]+60, pod_box["y"]+60, steps=4)
 page.wait_for_function("document.querySelectorAll('.folder-pod.is-dragging').length===1")
 page.keyboard.press("Escape")
 page.mouse.up()
 page.wait_for_function("document.querySelectorAll('.folder-pod.is-dragging').length===0")
 assert page.evaluate("window.saved===null"), "Escape-cancelled drag unexpectedly saved layout!"
 print("escape-during-drag ok")

 # 4a. A missed release must not strand the transparent desktop in FULL mode.
 def wait_pass():
    page.wait_for_function("""() => window.applied?.fullWindow===false &&
        applied.rects.length>=9 && !document.querySelector(
          '.folder-pod.is-dragging,.panel-drag-ghost,.morph-folder-panel.is-mounted,.closing-ghost-panel')""")

 def start_drag():
    wait_pass()
    page.evaluate("window.saved=null; window.captureLost=false")
    page.locator(".folder-pod").nth(2).hover(position={"x":20,"y":20})
    page.mouse.down()
    page.mouse.move(pod_box["x"]-50,pod_box["y"]+40,steps=5)
    page.wait_for_function("applied.fullWindow && !!document.querySelector('.folder-pod.is-dragging')")

 start_drag()
 page.evaluate("window.dropUp=true")
 page.mouse.up()
 page.evaluate("window.dropUp=false")
 page.wait_for_function("window.captureLost")
 wait_pass()
 assert page.evaluate("window.saved===null"), "Lost capture saved a stale drop"
 print("lost release and capture cleanup ok")

 # 4b. Suspend with the button held, then deliver a late up after resume.
 start_drag()
 page.evaluate("ev['suspend-state-changed']({payload:true})")
 page.evaluate("() => new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(()=>r(true))))")
 page.evaluate("""() => {
    ev['suspend-state-changed']({payload:false});
    ev['work-area-changed']({payload:{left:0,top:0,width:332,height:340}});
 }""")
 wait_pass()
 page.mouse.up()
 page.wait_for_timeout(160)
 assert page.evaluate("window.saved===null"), "Late release after resume modified the grid"
 print("suspend/resume interrupted drag ok")

 # Switching to a secure desktop can interrupt a drag without suspending WebView2.
 start_drag()
 page.evaluate("ev['desktop-input-reset']({payload:null})")
 wait_pass()
 page.mouse.up()
 page.wait_for_timeout(160)
 assert page.evaluate("window.saved===null"), "Desktop switch allowed an obsolete drop"
 print("desktop switch releases interrupted drag ok")

 # 4c. Duplicate down, one up: only the most recent handler may open the pod.
 first_pod=page.locator(".folder-pod").first
 first_pod.hover()
 page.mouse.down()
 first_pod.evaluate("""el=>el.dispatchEvent(new PointerEvent('pointerdown',{
   bubbles:true,pointerId:window.lastPointer,pointerType:'mouse',isPrimary:true,button:0,buttons:1
 }))""")
 page.mouse.up()
 page.locator(".morph-folder-panel.is-mounted .app-tile").first.wait_for()
 page.wait_for_function("applied.fullWindow")
 print("duplicate down opens only once")

 # 4d. Reject exactly one FULL -> PASS transition, then stay idle until it retries.
 page.evaluate("window.rejectPass=true; window.failedPass=false")
 page.keyboard.press("Escape")
 page.wait_for_function("window.failedPass")
 wait_pass()
 page.locator(".folder-pod").nth(1).click()
 page.locator(".app-tile",has_text="App0").first.wait_for()
 page.keyboard.press("Escape")
 wait_pass()
 assert not errors,errors
 print("failed region sync retried and next click ok")

 # 4e. Hold just the first closing frame. React and unrelated animations keep running.
 page.emulate_media(reduced_motion="no-preference")
 first_pod.click()
 page.locator(".morph-folder-panel.is-mounted .app-tile").first.wait_for()
 page.wait_for_function("applied.fullWindow")
 page.wait_for_timeout(380)
 page.evaluate("""() => {
    const raf=window.requestAnimationFrame, cancel=window.cancelAnimationFrame;
    let pending=null;
    window.heldClosingFrame=false;
    window.requestAnimationFrame=cb=>{
        if(!document.querySelector('.closing-ghost-panel'))return raf.call(window,cb);
        window.requestAnimationFrame=raf;
        window.heldClosingFrame=true;
        pending=cb;
        return -1;
    };
    window.cancelAnimationFrame=id=>{
        if(id===-1)pending=null;
        else cancel.call(window,id);
    };
    window.resumeClosingFrame=()=>{
        window.requestAnimationFrame=raf;
        window.cancelAnimationFrame=cancel;
        if(pending)raf.call(window,pending);
        delete window.resumeClosingFrame;
    };
 }""")
 try:
    page.keyboard.press("Escape")
    page.wait_for_function("heldClosingFrame && applied.fullWindow && !!document.querySelector('.closing-ghost-panel')")
    page.wait_for_timeout(1700)
    wait_pass()
 finally:
    page.evaluate("window.resumeClosingFrame()")
 first_pod.click()
 page.locator(".morph-folder-panel.is-mounted .app-tile").first.wait_for()
 page.keyboard.press("Escape")
 wait_pass()
 assert not errors,errors
 print("stalled closing frame released desktop and next click ok")

 # 4f. A lost release over an app tile must neither move nor launch the app.
 first_pod.click()
 tile=page.locator(".morph-folder-panel.is-mounted .app-tile").first
 tile.wait_for()
 page.wait_for_timeout(440)
 page.evaluate("window.saved=null;window.calls.length=0")
 tile.hover()
 page.mouse.down()
 tile_box=tile.bounding_box()
 page.mouse.move(tile_box["x"]+tile_box["width"]/2+12,
                 tile_box["y"]+tile_box["height"]/2,steps=3)
 page.wait_for_selector(".panel-drag-ghost")
 page.evaluate("window.dropUp=true")
 page.mouse.up()
 page.evaluate("window.dropUp=false")
 page.wait_for_selector(".panel-drag-ghost",state="detached")
 assert page.evaluate("window.saved===null && !calls.some(c=>c.name==='launch_item')")
 tile.click()
 wait_pass()
 assert page.evaluate("calls.filter(c=>c.name==='launch_item').length===1")
 print("cancelled tile drag ignored, next tile click launches once")

 cycles=int(os.environ.get("DC_UI_CYCLES","0"))
 if cycles:
    session=page.context.new_cdp_session(page)
    samples=[]
    for cycle in range(cycles+1):
        if cycle % 10 == 0:
            page.evaluate("calls.length=0")
            session.send("HeapProfiler.collectGarbage")
            counters=session.send("Memory.getDOMCounters")
            used=session.send("Runtime.getHeapUsage")["usedSize"]
            samples.append((counters["nodes"],counters["jsEventListeners"],used))
            print("cycle",cycle,"nodes, listeners, heap bytes",samples[-1],flush=True)
        if cycle==cycles:break
        page.locator(".folder-pod").first.click()
        page.locator(".app-tile").first.wait_for()
        page.wait_for_timeout(380)
        page.locator(".app-tile").first.click(button="right")
        page.locator(".win11-ctx-menu").first.wait_for()
        page.keyboard.press("Escape")
        page.locator(".win11-ctx-menu").first.wait_for(state="detached")
        page.locator(".folder-backdrop-scrim").dispatch_event("pointerdown")
        page.locator(".app-tile").first.wait_for(state="detached")
        page.locator(".closing-ghost-panel").wait_for(state="detached")
        assert page.locator(".closing-ghost-panel").count()==0
        assert not errors,errors
    if len(samples)>2:
        assert samples[-1][0] <= samples[1][0]+100,samples
        assert samples[-1][1] <= samples[1][1]+10,samples
        assert samples[-1][2] <= samples[1][2]+2*1024*1024,samples

 # 4g. IME composition Enter/Escape in CreateModal must not submit or dismiss prematurely
 page.evaluate("ev['tray-new-capsule']({payload:null})")
 modal_input=page.locator(".modal-input").first
 modal_input.wait_for()
 modal_input.fill("拼")
 modal_input.evaluate("el => el.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', isComposing: true, bubbles: true }))")
 modal_input.evaluate("el => el.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', isComposing: true, bubbles: true }))")
 assert page.locator(".modal-input").count()==1, "IME composing Enter/Escape dismissed CreateModal!"
 modal_input.press("Escape")
 page.locator(".modal-input").wait_for(state="detached")
 print("IME composing guard ok")

 # 5. Stack switch (explicitly reset window.saved first so boot save cannot mask failure)
 labels=page.locator('.folder-pod .item-label').all_text_contents()
 page.evaluate("window.saved=null")
 page.locator(".folder-pod button").first.click()
 page.wait_for_function("window.saved && saved.folders.length===10")
 assert labels!=page.locator('.folder-pod .item-label').all_text_contents()
 print("switch ok")

 # 6. Full grid blocks new capsule
 page.evaluate("ev['tray-new-capsule']({payload:null})")
 page.locator('.modal-input').fill("Extra")
 page.locator('.modal-input').press("Enter")
 page.wait_for_function("document.querySelector('[role=status]')?.innerText.includes('没有空位')")
 assert page.evaluate("saved.folders.length")==10
 print("full grid blocked")
 page.locator(".modal-input").press("Escape")

 # 7. Concurrent drops & exit guard
 page.evaluate("""() => {
   const drop=()=>ev['native-drag-drop']({payload:{x:65,y:50,paths:['mock.txt']}});
   drop();drop();ev['prepare-exit']({payload:true});
 }""")
 page.wait_for_function("!!window.releaseMove")
 assert page.evaluate("calls.filter(c=>c.name==='absorb_dropped_paths').length")==1
 assert not page.evaluate("calls.some(c=>c.name==='finish_exit')")
 page.evaluate("releaseMove()")
 page.wait_for_function("document.querySelector('[role=status]')?.innerText.includes('未能收纳')")
 print("concurrent drops and exit guarded")

 # 8. Recycle delete inside capsule flushes & removes tile
 page.locator(".folder-pod").first.click()
 page.locator(".app-tile").first.wait_for()
 page.wait_for_timeout(380)
 page.locator(".app-tile").first.click(button="right")
 page.locator(".win11-ctx-menu").first.wait_for()
 page.locator(".win11-tool-btn",has_text="删除").click()
 page.wait_for_function("calls.some(c=>c.name==='recycle_capsule_item')")
 page.locator(".app-tile").first.wait_for(state="detached")
 page.keyboard.press("Escape")
 page.wait_for_timeout(260)
 print("recycle delete ok")

 # 9. Failed save blocks exit; successful save syncs partial restore
 page.evaluate("fail=true;ev['prepare-exit']({payload:true})")
 page.wait_for_function("document.querySelector('[role=status]')?.innerText.includes('disk busy')")
 assert not page.evaluate("calls.some(c=>c.name==='finish_exit')")
 print("failed save blocks exit")
 page.evaluate("fail=false;ev['prepare-exit']({payload:true})")
 page.wait_for_function("saved.folders[0].title==='Updated'")
 assert page.locator(".folder-pod .item-label").first.inner_text()=="Updated"
 print("partial restore synced",errors)
 assert not errors

 # 10. RecoveryModal retains FULL hit-region even after emergencyRestoreNativeDesktop()
 page2=browser.new_page(viewport={"width":640,"height":480})
 page2.set_default_timeout(6000)
 errors2=[]
 page2.on("pageerror",lambda e:errors2.append(str(e)))
 page2.route("**/*",serve)
 page2.add_init_script("""window.ev2={};window.calls2=[];window.applied2=null;
 window.__TAURI_INTERNALS__={transformCallback:f=>f,invoke:async(name,args)=>{
   window.calls2.push({name,args});
   if(name==="get_initial_payload")throw Error("simulated corrupt config");
   if(name==="sync_hit_regions"){window.applied2=args;return null;}
   if(name==="emergency_restore_native_desktop"){
     window.applied2={fullWindow:false,rects:[]};
     if(window.ev2['native-icons-toggled'])window.ev2['native-icons-toggled']({payload:false});
     return null;
   }
   if(name==="plugin:event|listen"){window.ev2[args.event]=args.handler;return 1;}
   return null;
 }}""")
 page2.goto("http://dc.test/")
 page2.locator("[role=alertdialog]").wait_for()
 page2.wait_for_function("window.applied2?.fullWindow===true")
 page2.locator("button",has_text="恢复原生桌面图标").click()
 page2.wait_for_function("window.calls2.some(c=>c.name==='emergency_restore_native_desktop') && window.applied2?.fullWindow===true")
 assert not errors2,errors2
 print("recovery modal full hit-region retained ok")
 page2.close()
 # Single-screen devices: physical work area from Windows, logical CSS viewport in Edge.
 for w,h,dpr in [(1280,720,1),(1366,768,1.25),(1920,1080,1.5),(2560,1600,1.75),(3840,2160,2),(1080,1920,1.25)]:
    vp={"width":round(w/dpr),"height":round(h/dpr)-48}
    device=browser.new_page(viewport=vp,device_scale_factor=dpr)
    device.set_default_timeout(5000)
    device.route("**/*",serve)
    device.on("pageerror",lambda e:errors.append(str(e)))
    device.add_init_script("""const gm={originX:20,originY:16,cellW:104,cellH:108,podSize:56,iconTop:8,shortcutSize:56,autoArrange:false,occupiedCells:[]};
    window.__TAURI_INTERNALS__={transformCallback:f=>f,invoke:async(name,args)=>{
      if(name==='get_initial_payload')return {config:{activeGrid:'18x9',folders:Array.from({length:5},(_,i)=>({id:'f'+i,title:'Box'+i,col:17-i,row:8,apps:i?[]:Array.from({length:8},(_,j)=>({id:'a'+j,name:'App'+j,path:'app'+j+'.lnk',glyph:'globe',color:'#246',slot:j,vaulted:true}))})),desktopApps:[],alpha:0.5,blur:40,stiffness:520,damping:40,engine:'spring',timeScale:1,radius:38,podGridMode:'2x2',hideNativeIcons:false,autoSuspend:true,autostart:true,closeOnLaunch:true,showGridLines:false},
        scannedItems:[],wallpaper:{isDark:false},workArea:{left:0,top:0,width:Math.round(innerWidth*devicePixelRatio),height:Math.round(innerHeight*devicePixelRatio)},gridMetrics:gm};
      if(name==='fetch_desktop_grid_metrics')return gm;
      if(name==='save_layout_config')window.layout=args.config;
      if(name==='plugin:event|listen')return 1;
    }}""")
    device.goto("http://dc.test/")
    device.wait_for_function("document.querySelectorAll('.folder-pod').length===5")
    pods=device.locator('.folder-pod')
    def fits(box):
        return box and box['x']>=-1 and box['y']>=-1 and box['x']+box['width']<=vp['width']+1 and box['y']+box['height']<=vp['height']+1
    for pod in pods.all():
        assert fits(pod.bounding_box()),(vp,pod.bounding_box())
    pods.first.click()
    panel=device.locator('.morph-folder-panel').first
    panel.wait_for()
    device.wait_for_timeout(650)
    assert fits(panel.bounding_box()),(vp,panel.bounding_box())
    tiles=device.locator(".app-tile-icon")
    assert tiles.count()==8
    for icon in tiles.all():
        box=icon.bounding_box()
        assert fits(box) and abs(box['width']-box['height'])<=1, (vp,box)
    print("panel width",panel.bounding_box()["width"],"icon",tiles.first.bounding_box()["width"])
    device.keyboard.press("Escape")
    device.wait_for_timeout(450)
    device.set_viewport_size({"width":640,"height":480})
    device.wait_for_function("window.layout?.activeGrid==='5x4'")
    device.set_viewport_size(vp)
    device.wait_for_function("window.layout?.activeGrid!=='5x4'")
    assert pods.count()==5 and not errors, errors
    print("device fit",w,h,dpr)
    device.close()
 browser.close()
