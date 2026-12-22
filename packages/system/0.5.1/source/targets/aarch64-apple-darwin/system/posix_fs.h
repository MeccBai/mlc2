// Darwin POSIX path operations. Darwin mode_t is 16 bits.
int32_t mkdir(const int8_t *path, uint16_t mode);
int32_t rmdir(const int8_t *path);
int32_t unlink(const int8_t *path);
