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
    const char *confirmation=NULL;
    if (argc>3 && strcmp(argv[1],"--confirm")==0) {
        confirmation=argv[2];first=3;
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
        if (confirmation) {close(master);if (dup2(slave,STDIN_FILENO)<0) _exit(127);close(slave);}
        execvp(argv[first],argv+first);perror("execvp");_exit(127);
    }
    active_child=child;
    sigprocmask(SIG_SETMASK,&previous,NULL);
    if (confirmation) {
        close(slave);
        if (write(master,confirmation,strlen(confirmation))<0 || write(master,"\n",1)<0) return 127;
    }
    int status;
    while (waitpid(child,&status,0)<0) if (errno!=EINTR) return 127;
    active_child=0;
    if (master>=0) close(master);
    return WIFEXITED(status)?WEXITSTATUS(status):128+WTERMSIG(status);
}
