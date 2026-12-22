// POSIX path operations. mode_t is passed in the low bits of an integer argument.
int32_t mkdir(const int8_t *path, uint32_t mode);
int32_t rmdir(const int8_t *path);
int32_t unlink(const int8_t *path);

// Linux 64-bit directory streams. DIR and dirent are opaque here.
void *opendir(const int8_t *path);
void *readdir(void *dir);
int32_t closedir(void *dir);
int32_t *__errno_location(void);
