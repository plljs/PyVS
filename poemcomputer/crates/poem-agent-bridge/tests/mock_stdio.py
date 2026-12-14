import json,sys
engine=sys.argv[1]
def send(v): print(json.dumps(v),flush=True)
def event(method,p):send({'method':method,'params':p})
for line in sys.stdin:
 r=json.loads(line); m=r.get('method'); ident=r.get('id')
 if not m:
  if ident=='approval':
   assert r['result']['decision']=='decline'
   event('turn/completed',{'threadId':'thread-1','turn':{'id':'turn-1','status':'completed'}})
  continue
 if m=='initialize':result={'serverInfo':{'name':'mock','version':'1'}}
 elif m=='initialized':continue
 elif m in ['thread/start','thread/resume']:result={'thread':{'id':'thread-1'}}
 elif m=='turn/start':
  event('item/agentMessage/delta',{'threadId':'OTHER','turnId':'turn-1','delta':'must not leak'})
  event('item/agentMessage/delta',{'threadId':'thread-1','turnId':'turn-1','delta':'early text'})
  send({'id':'approval','method':'item/commandExecution/requestApproval','params':{'threadId':'thread-1','turnId':'turn-1','command':'echo test'}})
  result={'turn':{'id':'turn-1'}}
 elif m=='session/prompt':
  sid=r['params']['sessionId']
  event('session.status',{'sessionId':sid,'status':'idle'})
  event('session.event',{'sessionId':sid,'event':{'type':'agent/inbox/spliced','data':{'messageIds':['receipt-1']}}})
  event('session.event',{'sessionId':sid,'event':{'type':'tool/call','data':{'callId':'t','name':'read','arguments':'{}'}}})
  event('session.event',{'sessionId':sid,'event':{'type':'tool/result','data':{'message':{'callId':'t','content':[]}}}})
  event('session.event',{'sessionId':sid,'event':{'type':'assistant/message','data':{'message':{'content':[{'type':'text','text':'DSH done'}]}}}})
  event('session.status',{'sessionId':sid,'status':'idle'})
  result={'messageId':'receipt-1'}
 else:result={}
 send({'jsonrpc':'2.0','id':ident,'result':result})
