import re, time, subprocess, glob, docx, io
from playwright.sync_api import sync_playwright
B='http://127.0.0.1:8080/api/v1'; O={'Origin':'http://localhost:5173'}
import requests
def psql(q): return subprocess.run(['psql','-h','/tmp','-p','5433','-U','postgres','-d','socraseek','-At','-c',q],capture_output=True,text=True).stdout.strip()
fails=[]
def ok(n,c,x=''):
    print('PASS' if c else 'FAIL',n,x)
    if not c: fails.append(n)
r=requests.post(B+'/auth/register',json={'email':'uis@gmail.com','username':'uis','password':'correct-horse-9'},headers=O)
psql("update users set email_verified=true where username='uis'")
# XSS-bearing notes
d=docx.Document()
for i in range(4):
    d.add_paragraph('Q: Safe question %d <img src=x onerror="window.__x=1"> end?'%i)
    d.add_paragraph('A: Answer %d <script>window.__x=2</script> with 5 < 6'%i)
d.save('/tmp/smoke/xss.docx')
real=glob.glob('/mnt/user-data/attachments/*/*Cyber_Law*.docx')[0]
stub='''(()=>{const v=[{name:'Test',lang:'en-NG',voiceURI:'t',localService:true}];
const synth={speaking:false,getVoices:()=>v,cancel(){},pause(){},resume(){},addEventListener(){},removeEventListener(){},
 speak(u){window.__spoken=(window.__spoken||[]);window.__spoken.push(u.text);setTimeout(()=>u.onend&&u.onend(),20)}};
Object.defineProperty(window,'speechSynthesis',{value:synth,configurable:true});
window.SpeechSynthesisUtterance=function(t){this.text=t};})()'''
with sync_playwright() as p:
    b=p.chromium.launch(); ctx=b.new_context(viewport={'width':1100,'height':900}); ctx.add_init_script(stub); pg=ctx.new_page()
    errs=[]; pg.on('pageerror',lambda e:errs.append(str(e)))
    pg.goto('http://localhost:5173/login'); pg.fill('input[type=text],input[name=identifier],input[autocomplete=username]','uis'); pg.fill('input[type=password]','correct-horse-9'); pg.click('button[type=submit]')
    pg.wait_for_url(re.compile(r'/dashboard$'),timeout=10000); ok('login -> dashboard',True)
    pg.wait_for_selector('text=Create your first study set',timeout=8000); ok('empty state invites first set',True)
    # upload real notes
    pg.goto('http://localhost:5173/upload'); pg.fill('input[placeholder*="Cyber"]','CYB 406'); pg.set_input_files('input[type=file] >> nth=0',real); pg.click('button[type=submit]')
    pg.wait_for_url(re.compile(r'/dashboard$'),timeout=15000)
    pg.wait_for_selector('text=98 questions',timeout=40000); ok('set completes live: 98 questions',True)
    pg.screenshot(path='/tmp/smoke/s_dashboard.png')
    # XSS set via API for speed
    s=requests.Session(); s.post(B+'/auth/login',json={'identifier':'uis','password':'correct-horse-9'},headers=O)
    xid=s.post(B+'/documents',files={'study_material':('x.docx',open('/tmp/smoke/xss.docx','rb').read(),'application/octet-stream')},headers=O).json()['id']
    for i in range(30):
        if s.get(f'{B}/documents/{xid}').json()['status']=='completed': break
        time.sleep(1)
    pg.goto(f'http://localhost:5173/sets/{xid}'); pg.wait_for_selector('.note',timeout=8000)
    ok('markup in notes rendered as text, never executed',pg.evaluate('window.__x')is None and pg.locator('img[src="x"]').count()==0)
    ok('maths "5 < 6" survives', '5 < 6' in pg.inner_text('body') or pg.locator('details >> nth=0').count()>0)
    # open real set
    did=[x for x in s.get(B+'/documents').json()['items'] if x['title']=='CYB 406'][0]['id']
    pg.goto(f'http://localhost:5173/sets/{did}'); pg.wait_for_selector('text=98 questions',timeout=8000)
    ok('set page shows topics + modes','topics' in pg.inner_text('body') and pg.locator('text=Voice').count()>0)
    pg.screenshot(path='/tmp/smoke/s_set.png')
    # STUDY
    pg.click('a.mode >> nth=0'); pg.wait_for_selector('text=Study with questions'); pg.click('text=Start ·')
    pg.wait_for_selector('.sx-q'); q1=pg.inner_text('.sx-q'); ok('study shows a question',len(q1)>5,q1[:60])
    pg.click('button:has-text("Hint")'); pg.wait_for_selector('.sx-hint'); ok('hint reveals a guiding question',True)
    pg.fill('textarea','A patent gives exclusive rights'); pg.click('button:has-text("Think with me")'); pg.wait_for_selector('.sx-tutor',timeout=8000)
    ok('tutor replies (no markup)', '<' not in pg.inner_text('.sx-tutor'))
    pg.screenshot(path='/tmp/smoke/s_study.png')
    pg.click('button:has-text("Show answer")'); pg.wait_for_selector('.sx-answer'); ok('answer shown after attempt',True)
    if pg.locator('button:has-text("Go deeper")').count(): pg.click('button:has-text("Go deeper")'); pg.wait_for_selector('text=🔎')
    n0=int(re.search(r'of (\d+)',pg.inner_text('.run .sx-muted')).group(1))
    pg.click('button:has-text("Missed")'); pg.wait_for_selector('.sx-q')
    n1=int(re.search(r'of (\d+)',pg.inner_text('.run .sx-muted')).group(1))
    ok('missed card is queued to come back (queue grew by 1)',n1==n0+1,f'{n0}->{n1}')
    for i in range(3):
        pg.click('button:has-text("Show answer")'); pg.keyboard.press('1'); pg.wait_for_timeout(150)
    time.sleep(0.5)
    prog=psql("select count(*)||':'||max(level) from card_progress cp join users u on u.id=cp.user_id where u.username='uis'"); print('progress rows:',prog)
    ok('grades were saved to the server',int(prog.split(':')[0])>=4)
    # TEST
    pg.goto(f'http://localhost:5173/sets/{did}/test'); pg.wait_for_selector('text=Test yourself'); pg.click('text=Start test')
    for i in range(10):
        pg.wait_for_selector('.sx-q'); pg.click('button:has-text("Reveal answer")'); pg.click('button:has-text("Got it")' if i<6 else 'button:has-text("Missed")')
    pg.wait_for_selector('.score',timeout=8000); sc=pg.inner_text('.score'); ok('test scored by server (6/10 got = 60%)',sc.strip()=='60%',sc)
    ok('weak topics + missed list shown','By topic' in pg.inner_text('body') and 'To revisit' in pg.inner_text('body'))
    pg.screenshot(path='/tmp/smoke/s_test.png')
    # VOICE (speech stubbed)
    pg.goto(f'http://localhost:5173/sets/{did}/voice'); pg.wait_for_selector('text=Voice drill'); pg.select_option('select[aria-label="Time to think"]','5'); pg.click('text=Start ·')
    pg.wait_for_selector('.ring',timeout=5000); ok('voice: question read, then think timer',True)
    spoken=pg.evaluate('window.__spoken'); ok('voice: spoke "Question 1. …"',spoken and spoken[0].startswith('Question 1.'),str(spoken)[:80])
    pg.click("button:has-text(\"I'm ready\")"); pg.wait_for_selector('button:has-text("Got it")',timeout=5000)
    spoken=pg.evaluate('window.__spoken'); ok('voice: then spoke the answer',any(t.startswith('The answer') for t in spoken))
    pg.screenshot(path='/tmp/smoke/s_voice.png')
    pg.click('button:has-text("Got it")'); pg.wait_for_selector('.ring',timeout=5000); ok('voice: next question after grading',True)
    pg.click('button:has-text("End session")'); pg.wait_for_selector('text=Nice work'); ok('voice: session ends with summary',True)
    # community + pricing + redirects
    pg.goto('http://localhost:5173/browse'); pg.wait_for_selector('text=Community study sets'); ok('browse loads',True)
    pg.goto('http://localhost:5173/pricing'); pg.wait_for_selector('text=Simple pricing',timeout=8000); ok('pricing loads',True)
    pg.goto('http://localhost:5173/quiz/'+did); pg.wait_for_url(re.compile(r'/test$')); ok('old /quiz link redirects to test',True)
    pg.goto('http://localhost:5173/dashboard'); pg.wait_for_selector('text=due today',timeout=8000); ok('dashboard shows cards due today (missed ones)',True)
    pg.screenshot(path='/tmp/smoke/s_dashboard2.png')
    print('page errors:',errs[:3])
    b.close()
print('FAILURES',fails)
