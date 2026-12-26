import json,re,zipfile,numpy as np,os,subprocess,sys
sys.stdout.reconfigure(encoding='utf-8')
from concurrent.futures import ThreadPoolExecutor
from trial import V,M,cen,measure,ORCA,S
SRC='C:/Users/David/Desktop/3dPrinting/Xi/200头-careful.3mf'
A=np.array(json.load(open('fail/rots.json'))['face15_0'])
def build(fn,own,keep_script):
    m=M.copy();m[:3]=M[:3]@A.T;W=V@A.T;t=M[3]@A.T;c=(W.min(0)+W.max(0))/2;t[:2]+=cen[:2]-c[:2];t[2]-=W[:,2].min();m[3]=t
    zi=zipfile.ZipFile(SRC);zo=zipfile.ZipFile(fn,'w',zipfile.ZIP_DEFLATED);n=0
    for i in zi.infolist():
        d=zi.read(i)
        if i.filename=='3D/3dmodel.model':
            d,n=re.subn(r'(<item objectid="4"[^>]*transform=")[^"]+',lambda k:k.group(1)+' '.join('%.9f'%v for v in m.ravel()),d.decode());d=d.encode();assert n==1
        if i.filename=='Metadata/model_settings.config':
            d=d.decode();q=''.join(f'\n    <metadata key="{k}" value="{v}"/>' for k,v in own.items())
            d,n=re.subn(r'<object id="4">',lambda k:k.group(0)+q,d);assert n==1;d=d.encode()
        if i.filename=='Metadata/project_settings.config' and not keep_script:
            j=json.loads(d);j['post_process']=[];d=json.dumps(j,ensure_ascii=False).encode()
        zo.writestr(i.filename,d)
    zo.close()
F0={'support_critical_regions_only':'0'}
opts={'plain':F0,'brim5':{**F0,'brim_type':'outer_only','brim_width':'5','brim_object_gap':'0'},'brim8':{**F0,'brim_type':'outer_only','brim_width':'8','brim_object_gap':'0'}}
def go(n):
    d=f'fail/f/{n}';os.makedirs(d,exist_ok=True);build(d+'/p.3mf',opts[n],False)
    subprocess.run([ORCA,'--debug','1','--no-check','--slice','1','--outputdir',f'{S}/{d}',f'{S}/{d}/p.3mf'],stdout=open(d+'/log.txt','w'),stderr=subprocess.STDOUT)
    return n,measure(d+'/plate_1.gcode')
with ThreadPoolExecutor(3) as e:
    for r in e.map(go,opts):print(*r)
for n in opts: build(f'fail/f/{n}/keep.3mf',opts[n],True)
