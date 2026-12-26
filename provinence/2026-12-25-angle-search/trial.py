import json,sys,os,re,zipfile,subprocess,math,numpy as np
from concurrent.futures import ThreadPoolExecutor
from geo import load,P,R
from draw import parse
ORCA='C:/Program Files/Snapmaker_Orca/snapmaker-orca.exe';S=os.getcwd().replace('\\','/')
def upright(v):
    v=np.array(v,float);v/=np.linalg.norm(v)
    if v[2]<-.999999:return np.diag([1.,-1,-1])
    x,y,k=v[1],-v[0],1/(1+v[2]);return np.array([[1-y*y*k,x*y*k,y],[x*y*k,1-x*x*k,-x],[-y,x,1-(x*x+y*y)*k]])
V,F,M=load();cen=(V.min(0)+V.max(0))/2
def make(fn,rot,changes,obj={}):
    m=M.copy();m[:3]=M[:3]@rot.T;m[3]=M[3]@rot.T
    W=V@rot.T;c=(W.min(0)+W.max(0))/2;m[3,:2]+=cen[:2]-c[:2];m[3,2]-=W[:,2].min()
    zi=zipfile.ZipFile(P);zo=zipfile.ZipFile(fn,'w',zipfile.ZIP_DEFLATED,compresslevel=1)
    for i in zi.infolist():
        d=zi.read(i)
        if i.filename=='3D/3dmodel.model':
            d=re.sub(r'(<item objectid="4"[^>]*transform=")[^"]+',lambda k:k.group(1)+' '.join('%.9f'%v for v in m.ravel()),d.decode()).encode()
        if i.filename=='Metadata/project_settings.config':
            j=json.loads(d);j['post_process']=[]
            for k,v in changes.items(): j[k]=[v]*len(j[k]) if isinstance(j.get(k),list) else v
            d=json.dumps(j,ensure_ascii=False).encode()
        zo.writestr(i.filename,d)
    zo.close()
def measure(g):
    t=open(g,encoding='utf-8',errors='replace').read()
    tm=re.search(r'printing time \(normal mode\) = (.*)',t).group(1);h=sum(int(a)*{'d':86400,'h':3600,'m':60,'s':1}[b] for a,b in re.findall(r'(\d+)([dhms])',tm))
    o=parse(g,999);G={};bed={}
    for q in o:
        k='tower' if q[2]=='Prime tower' else 'sup' if q[2].startswith('Support') else 'brim' if q[2]=='Brim' else 'part'
        if q[2]=='Support interface':G['iface']=G.get('iface',0)+q[8]
        G[k]=G.get(k,0)+q[8]
        if q[0]==0:bed[k]=bed.get(k,0)+q[8]*2.405/.2
    f=2.405*1.24/1000
    return dict(min=round(h/60),sup_g=round(G.get('sup',0)*f,1),iface_g=round(G.get('iface',0)*f,2),tower_g=round(G.get('tower',0)*f,1),foot=round(bed.get('part',0)),brim=round(bed.get('brim',0)),pads=round(bed.get('sup',0)),top=round(max(q[1] for q in o if q[2] not in('Prime tower',)),1))
def run(name,rot,changes):
    d=f'fail/t/{name}';os.makedirs(d,exist_ok=True);g=d+'/plate_1.gcode'
    if not os.path.exists(g):
        make(d+'/p.3mf',rot,changes)
        r=subprocess.run([ORCA,'--debug','1','--no-check','--slice','1','--outputdir',f'{S}/{d}',f'{S}/{d}/p.3mf'],stdout=open(d+'/log.txt','w'),stderr=subprocess.STDOUT,creationflags=0x4000)
        os.remove(d+'/p.3mf')
        if not os.path.exists(g):return name,None
    return name,measure(g)
CARE={'prime_volume':'40','support_critical_regions_only':'0'}
if __name__=='__main__':
    rows=json.load(open('fail/geo.json'));pick=[]
    def add(r):
        u=np.array(r[1])
        if all(u@np.array(p[1])<math.cos(math.radians(7)) for p in pick):pick.append(r)
    for r in sorted(rows,key=lambda r:r[4]-.02*min(r[2],150))[:70]:
        if len(pick)<16:add(r)
    for r in sorted([r for r in rows if r[2]>60],key=lambda r:r[4]):
        if len(pick)<24:add(r)
    jobs=[('now',np.eye(3)),('auto',np.diag([1.,-1,-1]))]+[(re.sub(r'\W','_',r[0])+'_%d'%i,upright(r[1])) for i,r in enumerate(pick)]
    json.dump({n:r.tolist() for n,r in jobs},open('fail/rots.json','w'))
    with ThreadPoolExecutor(5) as ex: res=list(ex.map(lambda j:run(j[0],j[1],CARE),jobs))
    json.dump(dict(res),open('fail/trial.json','w'))
    for n,m in sorted(res,key=lambda r:(r[1] or {}).get('min',9999)):print(f'{n:14}',m, np.round(np.array(dict(jobs)[n])[2],2))
