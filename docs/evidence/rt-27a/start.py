"""Start only the RT27a runtime; cached WAR/JAR mounts are read-only."""
from prepare import BASE, JAVA
import subprocess
import sys

common = ['docker', 'run', '--network', 'container:rt27a-db',
          '--env-file', str(BASE/'runtime.env'), '-v', str(BASE/'official')+':/opt/tak',
          '-v', '/tmp/rt26-official-runtime/a/takserver.war:/opt/tak/takserver.war:ro',
          '-v', '/tmp/rt26-official-runtime/a/schemamanager.jar:/opt/tak/schemamanager.jar:ro',
          '-w', '/opt/tak']
if sys.argv[1] == 'schema':
    with (BASE/'schema.log').open('w') as log:
        subprocess.run(common+['--rm', JAVA, 'java', '-jar', 'schemamanager.jar', 'upgrade'],
                       check=True, stdout=log, stderr=subprocess.STDOUT)
else:
    for profile in ['config', 'messaging']:
        subprocess.run(common+['-d', '--name', 'rt27a-'+profile, JAVA, 'bash', '-c',
            '. ./setenv.sh; exec java -XX:ActiveProcessorCount=2 -Xmx768m '
            '-Dspring.profiles.active='+profile+',duplicatelogs -jar takserver.war'], check=True)
