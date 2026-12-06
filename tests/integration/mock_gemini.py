import json, re
from http.server import BaseHTTPRequestHandler, HTTPServer
def cards_from_material(m):
    topic='General'; cards=[]; q=None; a=[]
    def flush():
        nonlocal q,a
        if q and a:
            cards.append((topic,q,'\n'.join(a)))
        q=None; a=[]
    for line in m.split('\n'):
        t=line.strip()
        if t.startswith('# '): flush(); topic=t[2:]
        elif t.startswith('Q:'): flush(); q=t[2:].strip()
        elif t.startswith('A:'): a=[t[2:].strip()]
        elif q and a and t: a.append('- '+t if not t.startswith('-') else t)
    flush()
    out={}
    for tp,qq,aa in cards: out.setdefault(tp,[]).append({"question":qq,"answer":aa,"hints":["What is the broad area this belongs to?","What key term would you use?"],"deeper_question":"Why does this matter?" ,"deeper_answer":"Because it shapes how the law applies."})
    return {"topics":[{"title":k,"cards":v} for k,v in out.items()]}
class H(BaseHTTPRequestHandler):
    def log_message(self,*a): pass
    def do_POST(self):
        n=int(self.headers.get('content-length',0)); body=json.loads(self.rfile.read(n))
        prompt=body['contents'][0]['parts'][0]['text']; system=body['systemInstruction']['parts'][0]['text']
        if 'Socratic tutor' in system:
            ans=prompt.split("Student's latest answer:")[-1]
            text=json.dumps({"verdict":"correct" if 'patent' in ans.lower() else "partial","reply":"Good start. What protects the inventor from copycats?<b>x</b>"})
        else:
            m=prompt.split('<material>')[1].split('</material>')[0]
            text=json.dumps(cards_from_material(m))
        out={"candidates":[{"content":{"parts":[{"text":text}]}}]}
        b=json.dumps(out).encode(); self.send_response(200); self.send_header('content-type','application/json'); self.send_header('content-length',str(len(b))); self.end_headers(); self.wfile.write(b)
HTTPServer(('127.0.0.1',5056),H).serve_forever()
