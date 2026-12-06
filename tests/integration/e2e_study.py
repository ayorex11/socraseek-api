import requests, time, subprocess, glob, docx
B='http://127.0.0.1:8080/api/v1'; O={'Origin':'http://localhost:5173'}
def psql(q): return subprocess.run(['psql','-h','/tmp','-p','5433','-U','postgres','-d','socraseek','-At','-c',q],capture_output=True,text=True).stdout.strip()
fails=0
def ok(n,c,x=''):
    global fails
    print('PASS' if c else 'FAIL',n,x)
    if not c: fails+=1
def user(name):
    s=requests.Session()
    s.post(B+'/auth/register',json={'email':f'{name}@gmail.com','username':name,'password':'correct-horse-9'},headers=O)
    psql(f"update users set email_verified=true where username='{name}'")
    assert s.post(B+'/auth/login',json={'identifier':name,'password':'correct-horse-9'},headers=O).status_code==200
    return s
f=glob.glob('/mnt/user-data/attachments/*/*Cyber_Law*.docx')[0]
expected=sum(1 for p in docx.Document(f).paragraphs if p.text.startswith('Q:'))
print('Q: lines in the notes:',expected)
s=user('stu1'); s2=user('stu2')
r=s.post(B+'/documents',files={'study_material':('cyber.docx',open(f,'rb').read(),'application/octet-stream')},data={'document_title':'CYB406'},headers=O)
ok('upload',r.status_code==202,r.text[:120]); did=r.json()['id']
for i in range(60):
    d=s.get(f'{B}/documents/{did}').json()
    if d['status'] in('completed','failed'): break
    time.sleep(1)
ok('completed',d['status']=='completed',str(d.get('error_message')))
print('card_count',d['card_count'],'topics',len(d['topics']),[t['topic'] for t in d['topics']][:6])
ok('every Q&A kept as a card (cap 150)',d['card_count']==min(expected,150),f"{d['card_count']} vs {expected}")
ok('topics come from the docx headings',len(d['topics'])>=5 and any('Patents' in t['topic'] for t in d['topics']))
ok('no summary/pdf/audio fields',not any(k in d for k in('summary','pdf_view_url','audio_view_url','qa','flashcards')))
c=s.get(f'{B}/study/{did}/cards').json()
cards=c['cards']; ok('cards endpoint',len(cards)==d['card_count'])
ok('list answers kept as "- " lines',any('\n- ' in x['answer'] for x in cards))
ok('2 hints + deeper on cards',all(len(x['hints'])==2 and x['deeper_question'] for x in cards))
ok('all new at first',all(x['is_new'] and not x['is_due'] for x in cards))
ids=[x['id'] for x in cards]
r=s.post(f'{B}/study/{did}/reviews',json={'mode':'study','grades':[{'card_id':ids[0],'grade':'got'},{'card_id':ids[1],'grade':'got'},{'card_id':ids[2],'grade':'missed'},{'card_id':ids[3],'grade':'partial'}]},headers=O)
ok('study review saved',r.status_code==200 and r.json()['updated']==4 and r.json()['test'] is None,r.text[:150])
c2={x['id']:x for x in s.get(f'{B}/study/{did}/cards').json()['cards']}
ok('got -> level 1, not due',c2[ids[0]]['level']==1 and not c2[ids[0]]['is_due'])
ok('missed -> level 0, due now',c2[ids[2]]['level']==0 and c2[ids[2]]['is_due'] and not c2[ids[2]]['is_new'])
ok('partial -> level 0, due later',c2[ids[3]]['level']==0 and not c2[ids[3]]['is_due'])
sm=[x for x in s.get(B+'/study/summary').json() if x['document_id']==did][0]
ok('summary counts',sm['total']==d['card_count'] and sm['due']==1 and sm['new']==d['card_count']-4,str(sm))
r=s.post(f'{B}/study/{did}/reviews',json={'mode':'test','grades':[{'card_id':i,'grade':g} for i,g in zip(ids[:10],['got']*5+['partial']*2+['missed']*3)]},headers=O).json()
t=r['test']; ok('test scored (5 got, 2 partial of 10 = 60%)',t['percentage']==60 and t['total']==10,str(t)[:200])
ok('test breaks down by topic',len(t['by_topic'])>=1 and sum(x['total'] for x in t['by_topic'])==10)
ok('attempt stored',len(s.get(f'{B}/study/{did}/attempts').json())==1)
ok('foreign card id rejected',s.post(f'{B}/study/{did}/reviews',json={'mode':'study','grades':[{'card_id':999999,'grade':'got'}]},headers=O).status_code==400)
ok('empty grades rejected',s.post(f'{B}/study/{did}/reviews',json={'mode':'study','grades':[]},headers=O).status_code==400)
# probe
pid=[x for x in cards if 'patent' in x['question'].lower()][0]['id']
r=s.post(f'{B}/study/{did}/cards/{pid}/probe',json={'answer':'A patent gives exclusive rights','history':[]},headers=O)
ok('tutor says correct, reveals',r.status_code==200 and r.json()['verdict']=='correct' and r.json()['ready_to_reveal'],r.text[:200])
ok('tutor reply has no markup / no answer leak field','<' not in r.json()['reply'] and 'answer' not in r.json())
r=s.post(f'{B}/study/{did}/cards/{ids[5]}/probe',json={'answer':'no idea','history':[]},headers=O)
ok('partial keeps probing',r.json()['verdict']=='partial' and not r.json()['ready_to_reveal'])
r=s.post(f'{B}/study/{did}/cards/{ids[5]}/probe',json={'answer':'still unsure','history':[{'role':'student','text':'a'},{'role':'tutor','text':'q'},{'role':'student','text':'b'},{'role':'tutor','text':'q2'}]},headers=O)
ok('3rd student turn forces reveal',r.json()['ready_to_reveal'])
ok('empty answer rejected',s.post(f'{B}/study/{did}/cards/{ids[5]}/probe',json={'answer':'  ','history':[]},headers=O).status_code==400)
codes=[s.post(f'{B}/study/{did}/cards/{ids[5]}/probe',json={'answer':'x y','history':[]},headers=O).status_code for _ in range(12)]
ok('probe rate limited (12/min)',429 in codes,str(codes))
# privacy
ok('other user cannot read private cards',s2.get(f'{B}/study/{did}/cards').status_code==404)
ok('other user cannot grade',s2.post(f'{B}/study/{did}/reviews',json={'mode':'study','grades':[{'card_id':ids[0],'grade':'got'}]},headers=O).status_code==404)
s.patch(f'{B}/documents/{did}/visibility',json={'is_public':True},headers=O)
item=[i for i in s2.get(B+'/community').json()['items'] if i['id']==did]
ok('community lists set with card_count',len(item)==1 and item[0]['card_count']==d['card_count'],str(item)[:120])
ok('other user can study the public set',len(s2.get(f'{B}/study/{did}/cards').json()['cards'])==d['card_count'])
ok('their progress is separate',all(x['is_new'] for x in s2.get(f'{B}/study/{did}/cards').json()['cards']))
ok('raw upload deleted',psql(f"select upload_key is null from documents where id='{did}'")=='t')
ok('delete',s.delete(f'{B}/documents/{did}',headers=O).status_code==204 and s.get(f'{B}/study/{did}/cards').status_code==404)
print('FAILURES',fails)
