const {chromium}=require('playwright');(async()=>{const b=await chromium.launch();const errs=[];
const go=async(w,h,name,theme,fn)=>{const p=await b.newPage({viewport:{width:w,height:h},colorScheme:theme});p.on('pageerror',e=>errs.push(name+': '+e.message));p.on('console',m=>m.type()=='error'&&errs.push(name+': '+m.text()));
 await p.goto('file://'+__dirname+'/site/index.html');await p.waitForTimeout(900);if(fn)await fn(p);const o=await p.evaluate(()=>document.documentElement.scrollWidth-innerWidth);if(o>0)errs.push(name+': overflows '+o);
 await p.screenshot({path:name+'.png',fullPage:!fn});await p.close()};
await Promise.all([go(1360,900,'src/a-wide','light'),go(720,900,'src/a-pane','dark'),go(390,800,'src/a-phone','light'),
go(1360,900,'src/b-keys','light',async p=>{await p.click('#photo');await p.keyboard.press('z');await p.keyboard.press('Enter');await p.keyboard.press('p');await p.waitForTimeout(300)}),
go(1360,900,'src/c-board','light',async p=>{await p.click('[data-v=board]')}),go(1360,900,'src/d-log','light',async p=>{await p.click('[data-v=log]')}),
go(1360,900,'src/e-end','light',async p=>{await p.focus('#app');for(let i=0;i<5;i++)await p.keyboard.press('Enter');await p.waitForTimeout(200);console.log(await p.textContent('#end'),await p.textContent('#status'));await p.keyboard.press('Backspace');console.log(await p.textContent('#status'))})]);
console.log(errs.join('\n')||'no errors');await b.close()})()
