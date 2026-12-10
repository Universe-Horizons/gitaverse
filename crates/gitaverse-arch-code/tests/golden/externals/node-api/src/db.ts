import { Pool } from 'pg';
// import mysql from 'mysql2';

export const pool = new Pool({ connectionString: process.env.DATABASE_URL });
