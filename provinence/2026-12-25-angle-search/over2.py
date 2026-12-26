import numpy as np,sys
from draw import parse,COL
from PIL import Image,ImageDraw
im=Image.open('C:/Users/David/AppData/Local/Temp/claude/41b28b262e774f3b/5f6ef32b-cc33-4bb9-a164-573e0e1ce91c/images/1.png').convert('RGB')
a=np.asarray(im).astype(int);m=(a[:,:,0]-a[:,:,1]>2);M=m[::4,::4]
cand={'saved careful p1':'fail/p1/plate_1.gcode','original p1':'oh/base-1/plate_1.gcode','new careful p1':'run3/c1.gcode','careful p3':'fail/p3/plate_3.gcode','careful p4':'fail/p4/plate_4.gcode','careful p2':'fail/p2/plate_2.gcode','good':'C:/Users/David/Downloads/UG06_H-5_PLA_4h30m-good.gcode'}
box=(100,960,880,1740)
rng=np.random.default_rng(1);res=[]
def rast(o):
    P=[]
    for q in o:
        n=max(2,int(np.hypot(q[6]-q[4],q[7]-q[5])/.5));t=np.linspace(0,1,n);P.append(np.c_[q[4]+(q[6]-q[4])*t,q[5]+(q[7]-q[5])*t])
    return np.concatenate(P)
for name,fn in cand.items():
    o=[q for q in parse(fn,0.25) if q[0]==0]
    T=rast([q for q in o if q[2]=='Prime tower']);R=rast([q for q in o if q[2]!='Prime tower'])
    c=(T.min(0)+T.max(0))/2;T=T-c;R=R-c
    best=(-1,)
    for rot in(0,90,180,270):
        th=np.radians(rot);ux=np.array([np.cos(th),np.sin(th)]);uy=np.array([ux[1],-ux[0]])
        S=688/ (T[:,0].max()-T[:,0].min())
        def H(p,X):
            A=np.outer(X[:,0],ux)+np.outer(X[:,1],uy)   # photo-aligned mm, about tower centre
            B=A@np.array([[p[0],p[1]],[p[2],p[3]]]).T; w=1+A@p[4:6]
            return B/w[:,None]+p[6:8]
        def score(p):
            h=0
            for X,wt in((T,.4),(R,.6)):
                q=(H(p,X)/4).astype(int);ok=(q[:,0]>=0)&(q[:,1]>=0)&(q[:,0]<M.shape[1])&(q[:,1]<M.shape[0])
                hit=M[q[ok][:,1],q[ok][:,0]].sum()/len(X)
                cov=np.zeros_like(M);cov[q[ok][:,1],q[ok][:,0]]=1
                import_=cov
                h+=wt*hit
                C=cov if wt==.4 else C|cov
            from PIL import ImageFilter
            D=np.asarray(Image.fromarray((C*255).astype('uint8')).filter(ImageFilter.MaxFilter(5)))>0
            u=M[230:1000//1,:].copy()
            return h+ (D[230:]&M[230:]).sum()/max(1,M[230:].sum())
        p=np.array([S,0,0,S,0,0,490,1362.]);sg=np.array([1,1,1,1,.0008,.0008,12,12]);s=score(p)
        for i in range(260):
            z=p+rng.normal(size=8)*sg*(1 if i<130 else .3)
            v=score(z)
            if v>s:p,s=z,v
        if s>best[0]:best=(s,rot,p,H,o,c)
    res.append((best[0],name,best[1]));print(name,'score %.2f of 2'%best[0],'rot',best[1],flush=True)
    if best[0]>=max(r[0] for r in res):keep=best+(name,)
s,rot,p,H,o,c,name=keep;d=ImageDraw.Draw(im);th=np.radians(rot);ux=np.array([np.cos(th),np.sin(th)]);uy=np.array([ux[1],-ux[0]])
for q in o:
    X=H(p,np.array([[q[4],q[5]],[q[6],q[7]]])-c);d.line([tuple(X[0]),tuple(X[1])],fill=COL.get(q[2],(255,255,255)),width=2)
im.crop((80,900,1848,2800)).resize((884,950)).save('fail/over.png');print('best',name,p)
