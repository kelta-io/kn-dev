import { useState } from 'react';
import { helper } from './helper.ts';

export function Page(): string {
  return `${typeof useState} ${helper()}`;
}
