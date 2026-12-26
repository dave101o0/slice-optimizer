import json,re,zipfile,numpy as np,glob,sys
from trial import *
z=zipfile.ZipFile('C:/Users/David/Desktop/3dPrinting/Xi/200头-careful.3mf');s=z.read('3D/3dmodel.model').decode()
Mc=np.array(re.search(r'<item objectid="4"[^>]*transform="([^"]+)"',s).group(1).split(),float).reshape(4,3)
auto=(np.linalg.inv(M[:3])@Mc[:3]).T
print('auto check',np.round(auto@auto.T,3).tolist(),'up',np.round(auto[2],3))
old=json.load(open('fail/rots.json'));A=np.array(old['face15_0']);B=np.array(old['face15_1'])
CR={'prime_volume':'40'};jobs=[('autoCrit',auto,CR),('autoFull',auto,CARE),('A_crit',A,CR),('B_crit',B,CR)]
for az in(45,90,135):jobs.append((f'A_z{az}',R(0,0,az)@A,CARE))
for ax,ay in((8,0),(-8,0),(0,8),(0,-8)):jobs.append((f'A_x{ax}_y{ay}',R(ax,ay)@A,CARE))
json.dump({j[0]:j[1].tolist() for j in jobs},open('fail/rots2.json','w'))
with ThreadPoolExecutor(6) as ex:res=list(ex.map(lambda j:run(*j),jobs))
json.dump(dict(res),open('fail/trial2.json','w'))
for n,m in res:print(f'{n:10}',m)
