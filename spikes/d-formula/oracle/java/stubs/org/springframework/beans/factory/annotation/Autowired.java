package org.springframework.beans.factory.annotation;

import java.lang.annotation.*;

/** Compile-only stub. */
@Retention(RetentionPolicy.RUNTIME)
public @interface Autowired {
    boolean required() default true;
}
