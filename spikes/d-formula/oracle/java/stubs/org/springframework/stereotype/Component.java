package org.springframework.stereotype;

import java.lang.annotation.*;

/** Compile-only stub so the reference formula sources build without Spring. */
@Retention(RetentionPolicy.RUNTIME)
@Target(ElementType.TYPE)
public @interface Component {
    String value() default "";
}
