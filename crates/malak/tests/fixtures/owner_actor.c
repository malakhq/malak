/* A real, unseated native parent for owner-terminal integration fixtures.
 * It forwards the command and exit status, retaining its native identity until
 * the command ends. With --confirm, only stdin uses a PTY: JSON stdout remains
 * ordinary stdout. This helper is never part of the product binary. */
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <sys/wait.h>
#include <signal.h>
#ifdef __APPLE__
#include <util.h>
#else
#include <pty.h>
#endif
static volatile sig_atomic_t active_child=0;
static void forward_signal(int number) {if (active_child>0) kill((pid_t)active_child,number);}
int main(int argc, char **argv) {
    int first=1, master=-1, slave=-1;
    int plan=argc>2 && strcmp(argv[1],"--confirm-board-plan")==0;
    int errors[2]={-1,-1};
    const char *confirmation=NULL;
    if (plan || (argc>3 && strcmp(argv[1],"--confirm")==0)) {
        if (plan) {first=2;if (pipe(errors)<0) return 127;}
        else {confirmation=argv[2];first=3;}
        if (openpty(&master,&slave,NULL,NULL,NULL)<0) {perror("openpty");return 127;}
    }
    if (argc<=first) return 127;
    sigset_t watched, previous;
    sigemptyset(&watched);sigaddset(&watched,SIGINT);sigaddset(&watched,SIGTERM);
    if (sigprocmask(SIG_BLOCK,&watched,&previous)<0) return 127;
    struct sigaction action;
    memset(&action,0,sizeof(action));action.sa_handler=forward_signal;sigemptyset(&action.sa_mask);
    sigaction(SIGINT,&action,NULL);sigaction(SIGTERM,&action,NULL);
    pid_t child=fork();
    if (child<0) {perror("fork");return 127;}
    if (!child) {
        signal(SIGINT,SIG_DFL);signal(SIGTERM,SIG_DFL);
        sigprocmask(SIG_SETMASK,&previous,NULL);
        if (confirmation || plan) {close(master);if (dup2(slave,STDIN_FILENO)<0) _exit(127);close(slave);}
        if (plan) {close(errors[0]);if (dup2(errors[1],STDERR_FILENO)<0) _exit(127);close(errors[1]);}
        execvp(argv[first],argv+first);perror("execvp");_exit(127);
    }
    active_child=child;
    sigprocmask(SIG_SETMASK,&previous,NULL);
    if (confirmation) {
        close(slave);
        if (write(master,confirmation,strlen(confirmation))<0 || write(master,"\n",1)<0) return 127;
    }
    if (plan) {
        close(slave);close(errors[1]);
        char line[8192], byte;size_t count=0;
        for (;;) {
            ssize_t got=read(errors[0],&byte,1);
            if (got<0 && errno==EINTR) continue;
            if (got<=0) break;
            if (write(STDERR_FILENO,&byte,1)<0) return 127;
            if (count==sizeof(line)-1 || byte=='\n') count=0;
            line[count++]=byte;line[count]='\0';
            char *start=strstr(line,"Type "), *end=start?strstr(start+5," to "):NULL;
            if (end && count>=2 && strcmp(line+count-2,": ")==0 &&
                (strstr(end," to board start ") || strstr(end," to board stop ") ||
                 strstr(end," to board status ") || strstr(end," to recipe board status "))) {
                if (write(master,start+5,(size_t)(end-start-5))<0 || write(master,"\n",1)<0) return 127;
                /* A real terminal echoes the entered newline before diagnostics. */
                if (write(STDERR_FILENO,"\n",1)<0) return 127;
                count=0;
            }
        }
        close(errors[0]);
    }
    int status;
    while (waitpid(child,&status,0)<0) if (errno!=EINTR) return 127;
    active_child=0;
    if (master>=0) close(master);
    return WIFEXITED(status)?WEXITSTATUS(status):128+WTERMSIG(status);
}
