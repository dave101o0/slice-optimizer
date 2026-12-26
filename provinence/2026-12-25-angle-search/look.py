import json,numpy as np
from geo import load
from draw import parse
from PIL import Image,ImageDraw
from scipy.spatial import cKDTree
V,F,M=load();rots={**json.load(open('fail/rots.json')),**json.load(open('fail/rots2.json'))}
def frame(r):
    W=V@np.array(r).T;return W
cen=(V.min(0)+V.max(0))/2
def shade(W,F,mark,view,size=430):
    # orthographic painter by z-buffer on triangle centroids + fill
    az,el=np.radians(view);rz=np.array([[np.cos(az),-np.sin(az),0],[np.sin(az),np.cos(az),0],[0,0,1]]);rx=np.array([[1,0,0],[0,np.cos(el),-np.sin(el)],[0,np.sin(el),np.cos(el)]])
    X=W@rz.T@rx.T;n=np.cross(X[F[:,1]]-X[F[:,0]],X[F[:,2]]-X[F[:,0]]);l=np.linalg.norm(n,axis=1)+1e-12;n=n/l[:,None]
    vis=np.nonzero(n[:,1]<0)[0];o=vis[np.argsort(-X[F[vis]][:,:,1].mean(1))]
    k=size/80;c=(X.min(0)+X.max(0))/2;im=Image.new('RGB',(size,size),(32,36,44));d=ImageDraw.Draw(im)
    for i in o:
        s=int(70+150*max(0,-n[i,1]*.7+n[i,2]*.3));col=(s,s,s) if not mark[i] else (min(255,s+90),int(s*.25),int(s*.75))
        d.polygon([(size/2+(X[j,0]-c[0])*k,size/2-(X[j,2]-c[2])*k) for j in F[i]],fill=col)
    return im
names=['autoCrit','autoFull','face15_0','A_crit','face15_1'];Wd=Image.new('RGB',(430*6,430*len(names)))
for row,n in enumerate(names):
    r=rots[{'A_crit':'face15_0'}.get(n,n)];W=frame(r);c=(W.min(0)+W.max(0))/2;W=W-[c[0]-cen[0],c[1]-cen[1],W[:,2].min()]
    o=parse(f'fail/t/{n}/plate_1.gcode',999);Q=[]
    for q in o:
        if q[2]=='Support interface':
            m=max(2,int(np.hypot(q[6]-q[4],q[7]-q[5])/.6));t=np.linspace(0,1,m);Q.append(np.c_[q[4]+(q[6]-q[4])*t,q[5]+(q[7]-q[5])*t,np.full(m,q[1])])
    C=W[F].mean(1);mark=np.zeros(len(F),bool)
    if Q: dd,_=cKDTree(np.concatenate(Q)).query(C);mark=dd<.7
    e=np.cross(W[F[:,1]]-W[F[:,0]],W[F[:,2]]-W[F[:,0]]);ar=np.linalg.norm(e,axis=1)/2;print(n,'touched mm2',round(ar[mark].sum()))
    for col,v in enumerate([(20,20),(-160,20)]): Wd.paste(shade(W,F,mark,v),(col*430,row*430))
    for col,v in enumerate([(20,20),(110,20),(200,20),(290,20)]): Wd.paste(shade(V,F,mark,v),((col+2)*430,row*430))
    ImageDraw.Draw(Wd).text((5,row*430+5),n+'  as printed | then upright views',fill='white')
Wd.save('fail/look.png')
