import { Column, Entity, JoinTable, ManyToMany, PrimaryGeneratedColumn } from "typeorm";
import { Customer } from "./Customer";

@Entity("products")
export class Product {
  @PrimaryGeneratedColumn()
  id: number;

  @Column({ unique: true })
  sku: string;

  @ManyToMany(() => Customer)
  @JoinTable()
  watchers: Customer[];
}

/* @Entity("drafts") is not mapped yet. */
export class Draft {
  title: string;
}
