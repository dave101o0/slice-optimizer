import zipfile,re,numpy as np,json,sys,time
from scipy.spatial import ConvexHull
P='C:/Users/David/Desktop/3dPrinting/Xi/200头.3mf'
def load():
    z=zipfile.ZipFile(P);x=z.read('3D/Objects/UG06_H-5.stl_5.model').decode()
    V=np.array(re.findall(r'<vertex x="([^"]+)" y="([^"]+)" z="([^"]+)"',x),float)
    F=np.array(re.findall(r'<triangle v1="(\d+)" v2="(\d+)" v3="(\d+)"',x),int)
    print('painted faces',len(re.findall('paint_supports',x)))
    s=z.read('3D/3dmodel.model').decode();t=re.search(r'<item objectid="4"[^>]*transform="([^"]+)"',s).group(1)
    M=np.array(t.split(),float).reshape(4,3);return V@M[:3]+M[3],F,M   # rows
def R(ax,ay,az=0):
    a,b,c=np.radians([ax,ay,az]);X=np.array([[1,0,0],[0,np.cos(a),-np.sin(a)],[0,np.sin(a),np.cos(a)]]);Y=np.array([[np.cos(b),0,np.sin(b)],[0,1,0],[-np.sin(b),0,np.cos(b)]]);Z=np.array([[np.cos(c),-np.sin(c),0],[np.sin(c),np.cos(c),0],[0,0,1]]);return Z@Y@X
def up_of(r): return r[2]     # row: direction (current frame) that ends up vertical
def measure(V,F,N,A,C,up):
    h=V@up;lo=h.min();H=h.max()-lo;nz=N@up;cz=C@up-lo
    foot=(A*-nz)[(nz<-.97)&(cz<.25)].sum()
    over=(nz<-np.cos(np.radians(35)))&(cz>.3)
    a=(A*-nz)[over].sum();vol=(A*-nz*cz)[over].sum()
    return foot,a,vol/1000,H
if __name__=='__main__':
    V,F,M=load();e1=V[F[:,1]]-V[F[:,0]];e2=V[F[:,2]]-V[F[:,0]];c=np.cross(e1,e2)
    A=np.linalg.norm(c,axis=1)/2;ok=A>1e-9;F=F[ok];N=c[ok]/(2*A[ok,None]);A=A[ok];C=V[F].mean(1)
    print('tris',len(F),'size',np.ptp(V,0),'vol',(np.einsum('ij,ij->i',V[F[:,0]],np.cross(V[F[:,1]],V[F[:,2]]))).sum()/6)
    dirs={}
    for ax in range(0,360,15):
        for ay in range(-90,91,15):
            u=up_of(R(ax,ay));k=tuple(np.round(u,3)+0.)
            dirs.setdefault(k,(f'x{ax} y{ay}',u))
    hull=ConvexHull(V);ha={}
    for eq,s in zip(hull.equations,hull.simplices):
        k=tuple(np.round(eq[:3],2)+0.);ar=np.linalg.norm(np.cross(V[s[1]]-V[s[0]],V[s[2]]-V[s[0]]))/2;ha.setdefault(k,[0,eq[:3]]);ha[k][0]+=ar
    for k,(ar,n) in ha.items():
        if ar>15: dirs.setdefault(('f',)+k,(f'face{ar:.0f}',-n))
    rows=[]
    for n,u in dirs.values(): rows.append((n,u.tolist())+tuple(float(v) for v in measure(V,F,N,A,C,u)))
    json.dump(rows,open('fail/geo.json','w'));print(len(rows),'directions')
    fm='%-10s foot %6.1f  overhang %6.0f mm2  support %6.1f cm3  high %5.1f'
    print('current ',fm%(('',)+measure(V,F,N,A,C,np.array([0,0,1.]))))
    print('--least support');[print(fm%((r[0],)+r[2:]),np.round(r[1],2)) for r in sorted(rows,key=lambda r:r[4])[:22]]
    print('--biggest foot');[print(fm%((r[0],)+r[2:]),np.round(r[1],2)) for r in sorted(rows,key=lambda r:-r[2])[:14]]
