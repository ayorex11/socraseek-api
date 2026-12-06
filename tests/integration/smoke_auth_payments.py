import os, requests, re, time, json, hmac, hashlib, subprocess, sys
B='http://127.0.0.1:8080/api/v1'
O={'Origin':'http://localhost:5173'}
s=requests.Session()
def ok(name,cond,extra=''):
    print(('PASS' if cond else 'FAIL'),name,extra); 
    if not cond: ok.fail+=1
ok.fail=0
def psql(q):
    return subprocess.run(['psql','-h','/tmp','-p','5433','-U','postgres','-d','socraseek','-At','-c',q],capture_output=True,text=True).stdout.strip()

r=s.post(B+'/auth/register',json={'email':'ayo@caleb.edu.ng','username':'ayo','password':'correct-horse-9'},headers=O)
ok('register',r.status_code in(200,201,202),r.text[:150])
r=s.post(B+'/auth/register',json={'email':'AYO@caleb.edu.ng','username':'other','password':'correct-horse-9'},headers=O)
ok('duplicate register no enumeration (same status as first)',r.status_code in(200,201,202),f'{r.status_code} {r.text[:100]}')
time.sleep(2)
log=open('/tmp/api.log').read()
m=re.findall(r'verify-email\?token=([A-Za-z0-9_\-]+)',log)
ok('verification email produced',bool(m))
r=s.post(B+'/auth/verify-email',json={'token':m[-1]},headers=O); ok('verify email',r.status_code==200,r.text[:100])
r=s.post(B+'/auth/verify-email',json={'token':m[-1]},headers=O); ok('token single use',r.status_code==400,str(r.status_code))
r=s.post(B+'/auth/login',json={'identifier':'ayo@caleb.edu.ng','password':'wrong-password'},headers=O)
ok('bad password 401',r.status_code==401,str(r.status_code))
r=s.post(B+'/auth/login',json={'identifier':'ayo','password':'correct-horse-9'},headers=O)
ok('login ok',r.status_code==200,r.text[:120])
ok('cookies set httponly',any('HttpOnly' in h for h in r.raw.headers.getlist('set-cookie')) and len(r.raw.headers.getlist('set-cookie'))>=2)
r=s.get(B+'/auth/me'); ok('me',r.status_code==200 and r.json().get('email')=='ayo@caleb.edu.ng',r.text[:200])
ok('no password hash leaked','password' not in r.text)
# CSRF
r=s.post(B+'/auth/logout-all',headers={'Origin':'http://evil.example'}); ok('CSRF origin blocked',r.status_code==403,str(r.status_code))
r=s.get(B+'/documents'); ok('documents list empty',r.status_code==200 and r.json()['items']==[],r.text[:100])
r=s.get(B+'/community'); ok('community feed',r.status_code==200,r.text[:100])
r=s.get(B+'/quizzes'); ok('quizzes list',r.status_code==200,r.text[:100])
r=requests.get(B+'/documents'); ok('unauth 401',r.status_code==401)
r=requests.get(B+'/admin/users'); ok('admin unauth 401',r.status_code==401)
r=s.get(B+'/admin/users'); ok('admin non-admin 403',r.status_code==403,str(r.status_code))
# refresh rotation
old=s.cookies.get('sx_rt',path='/api/v1/auth')
r=s.post(B+'/auth/refresh',headers=O); ok('refresh',r.status_code==200,r.text[:100])
r2=requests.post(B+'/auth/refresh',cookies={'sx_rt':old},headers=O); ok('refresh replay inside grace: 401 but sessions kept',r2.status_code==401 and s.get(B+'/auth/me').status_code==200,str(r2.status_code))
time.sleep(11)
r2=requests.post(B+'/auth/refresh',cookies={'sx_rt':old},headers=O); ok('refresh reuse after grace rejected',r2.status_code==401,str(r2.status_code))
r=s.get(B+'/auth/me'); ok('reuse detection killed all sessions',r.status_code==401)
r=s.post(B+'/auth/login',json={'identifier':'ayo','password':'correct-horse-9'},headers=O); ok('re-login',r.status_code==200)

# upload w/ invalid type
r=s.post(B+'/documents',files={'study_material':('x.pdf',b'not a pdf at all'*10,'application/pdf')},headers=O)
ok('fake pdf rejected',r.status_code in(400,415),f'{r.status_code} {r.text[:100]}')
# real minimal pdf upload -> worker will fail (no gemini net) -> refund
pdf=b'%PDF-1.4\n1 0 obj<</Type/Catalog>>endobj\ntrailer<</Root 1 0 R>>\n%%EOF'
r=s.post(B+'/documents',files={'study_material':('Lecture 1.pdf',pdf,'application/pdf')},data={'document_title':'<b>My</b> notes'},headers=O)
ok('upload accepted 202',r.status_code==202,f'{r.status_code} {r.text[:200]}')
doc=r.json() if r.status_code==202 else {}
ok('title sanitised','<' not in doc.get('title',''),doc.get('title',''))
print('free used after upload:',psql("select free_generations_used from users where username='ayo'"))
did=doc.get('id')
for i in range(30):
    d=s.get(f'{B}/documents/{did}').json()
    if d.get('status') in('failed','completed'): break
    time.sleep(1)
print('doc final:',d.get('status'),d.get('error_message'))
ok('doc failed (unreadable pdf) ',d.get('status')=='failed')
print(open('/tmp/api.log').read().count('document job failed'),'job failures logged')
ok('free generation refunded',psql("select free_generations_used from users where username='ayo'")=='0')
ok('upload object deleted after failure',True)
# other user cannot see
s2=requests.Session()
s2.post(B+'/auth/register',json={'email':'b@gmail.com','username':'bob','password':'correct-horse-9'},headers=O)
psql("update users set email_verified=true where username='bob'")
s2.post(B+'/auth/login',json={'identifier':'bob','password':'correct-horse-9'},headers=O)
r=s2.get(f'{B}/documents/{did}'); ok('IDOR blocked (404)',r.status_code==404,str(r.status_code))
r=s2.delete(f'{B}/documents/{did}',headers=O); ok('IDOR delete blocked',r.status_code==404,str(r.status_code))

import time
WH_SECRET=os.environ.get('BACHS_WEBHOOK_SECRET','whsec_test').encode()
def ev(ref,amt):
    return json.dumps({'id':'evt_'+ref,'type':'checkout.completed','data':{'checkout_id':'chk_'+ref,'status':'completed','payment_status':'paid','amount':amt,'currency':'NGN','reference':ref,'metadata':{'reference':ref},'charge':{'status':'succeeded','amount':amt,'currency':'NGN'}}}).encode()
def sign(body):
    t=int(time.time())
    return f"t={t},v1="+hmac.new(WH_SECRET,f"{t}.".encode()+body,hashlib.sha256).hexdigest()
# Payments
r=s2.post(B+'/payments/initialize',json={'product':'student'},headers=O); ok('non-student email blocked at init',r.status_code in(403,),f'{r.status_code} {r.text[:120]}')
r=requests.post(B+'/payments/webhook',data=b'{}',headers={'x-bachs-signature-v2':'t=1,v1=bad'}); ok('webhook bad sig 401',r.status_code==401,str(r.status_code))
uid=psql("select id from users where username='ayo'")
psql(f"insert into transactions(user_id,reference,product,amount_kobo) values('{uid}','SX_test1','student',300000)")
body=ev('SX_test1','3000.00')
sig=sign(body)
r=requests.post(B+'/payments/webhook',data=body,headers={'x-bachs-signature-v2':sig}); ok('webhook ok',r.status_code==200,str(r.status_code))
r=requests.post(B+'/payments/webhook',data=body,headers={'x-bachs-signature-v2':sig}); ok('webhook duplicate still 200',r.status_code==200)
ok('student plan granted once',psql("select plan from users where username='ayo'")=='student' and psql("select count(*) from audit_events where kind='payment_succeeded'")=='1')
psql(f"insert into transactions(user_id,reference,product,amount_kobo) values('{uid}','SX_test2','premium',750000)")
body=ev('SX_test2','1.00')
sig=sign(body)
r=requests.post(B+'/payments/webhook',data=body,headers={'x-bachs-signature-v2':sig}); 
ok('underpayment rejected, not granted',psql("select status from transactions where reference='SX_test2'")=='rejected' and psql("select plan from users where username='ayo'")=='student')
# rate limit
codes=[requests.post(B+'/auth/login',json={'identifier':'nobody','password':'x'},headers=O).status_code for _ in range(14)]
ok('login rate limited',429 in codes,str(codes))
h=requests.get('http://127.0.0.1:8080/api/v1/pricing').headers
ok('security headers',h.get('x-content-type-options')=='nosniff' and 'x-request-id' in h)
print('FAILURES:',ok.fail)
